// SPDX-License-Identifier: MIT OR Apache-2.0
//! The commands that an owner types. They change the same file that the running server reads, so each one counts at
//! once, and nobody can reach them over the network.

use std::error::Error;
use std::io::{ErrorKind, IsTerminal, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};
use qrcode::QrCode;
use qrcode::render::unicode::Dense1x2;
use tokio::signal::unix::{SignalKind, signal};

use sensor_server::measure::{Correction, Measure, decimal, parse_decimal};
use sensor_server::messages::{self, Read, Topic};
use sensor_server::network::Identity;
use sensor_server::store::{BROKER, Broker, MOST_SHARED, Sensor, Store};
use sensor_server::units::Unit;
use sensor_server::{announce, api, code, devices, home, mqtt, network, store, when};

/// Like `println!`, for a reader that may stop early, as `head` does. Then there is nobody left to tell.
macro_rules! say {
    ($($text:tt)*) => {
        if let Err(error) = writeln!(std::io::stdout(), $($text)*) {
            std::process::exit(if error.kind() == ErrorKind::BrokenPipe { 0 } else { 1 });
        }
    };
}

type Done = Result<(), Box<dyn Error>>;

/// Collects readings from home sensors, keeps them, and serves them to apps on the same network.
#[derive(Parser)]
#[command(version, arg_required_else_help = true)]
struct Cli {
    /// The folder that holds the database
    #[arg(long, global = true, value_name = "FOLDER")]
    data: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server until it is stopped
    Run,
    /// Show a code that lets one app in
    Pair,
    /// List the devices that send readings in, or change them
    Devices {
        #[command(subcommand)]
        change: Option<Devices>,
    },
    /// Show the MQTT broker and the topics to listen to, or change them
    Mqtt {
        #[command(subcommand)]
        change: Option<Mqtt>,
    },
    /// List the paired apps, or remove one
    Apps {
        #[command(subcommand)]
        change: Option<Apps>,
    },
    /// List the sensors, or change one
    Sensors {
        #[command(subcommand)]
        change: Option<Sensors>,
    },
    /// Show the settings, or change one
    Settings {
        #[command(subcommand)]
        change: Option<Settings>,
    },
}

#[derive(Subcommand)]
enum Apps {
    /// End an app's access
    Remove { number: i64 },
}

#[derive(Subcommand)]
enum Devices {
    /// Make an address for a device, or for a gateway with many sensors, to send readings to
    Add { name: String },
    /// Stop listening to a device. Its sensors stay, with their readings
    Remove { number: i64 },
}

#[derive(Subcommand)]
enum Mqtt {
    /// Say where the broker is. It must be in the home network
    Broker {
        /// Its name or address, such as `localhost`
        host: String,
        #[arg(long, default_value_t = 1883, value_parser = clap::value_parser!(u16).range(1..))]
        port: u16,
        /// The user to log in as. The command then asks for the password, or reads it from a pipe
        #[arg(long)]
        user: Option<String>,
    },
    /// Forget the broker, and stop listening to it
    Forget,
    /// Listen to a topic, such as `zigbee2mqtt/+`
    Add {
        topic: String,
        /// What to read, as MEASURE, MEASURE=FIELD, or MEASURE=FIELD:UNIT. Without it, the server looks for the fields
        /// it knows. Without a field, the whole message is the number
        #[arg(long, value_name = "WHAT", value_parser = to_read)]
        read: Vec<Read>,
        /// Let every message belong to one sensor with this name. Otherwise, each topic is a sensor
        #[arg(long, value_name = "NAME")]
        sensor: Option<String>,
    },
    /// Stop listening to a topic. Its sensors stay, with their readings
    Remove { number: i64 },
}

#[derive(Subcommand)]
enum Sensors {
    /// Give a sensor another name
    Rename { number: i64, name: String },
    /// Let paired apps read a sensor
    Share { number: i64 },
    /// Stop sharing a sensor. Its readings are still collected
    Hide { number: i64 },
    /// Let an old sensor carry on with a new device: `new` is the number that the new device got in the list
    Replace { old: i64, new: i64 },
    /// Delete a sensor and every reading it gave. This can't be undone
    Delete {
        number: i64,
        /// Yes, delete them all
        #[arg(long)]
        yes: bool,
    },
    /// Correct what a sensor measures from now on. Earlier readings stay as they are
    Correct {
        number: i64,
        /// Such as `air_temperature`
        #[arg(value_parser = measure)]
        measure: Measure,
        #[command(flatten)]
        by: By,
    },
}

/// The corrected value is the measured one, times `scale`, plus `offset`.
#[derive(Args)]
struct By {
    /// What to multiply by, such as `1.02`
    #[arg(long, default_value = "1", allow_hyphen_values = true)]
    scale: String,
    /// What to add, such as `-0.5`, in the unit that `sensors` shows
    #[arg(long, default_value = "0", allow_hyphen_values = true)]
    offset: String,
}

#[derive(Subcommand)]
enum Settings {
    /// The name that apps show for this server
    Name { name: String },
    /// The port to listen on, from the next start
    Port {
        #[arg(value_parser = clap::value_parser!(u16).range(1..))]
        port: u16,
    },
    /// The port that devices send readings to, from the next start
    DevicePort {
        #[arg(value_parser = clap::value_parser!(u16).range(1..))]
        port: u16,
    },
    /// Whether to announce the server over Bonjour, so that apps find it
    Announce { switch: Switch },
    /// Whether to answer addresses outside the home network. An app must still pair
    Outside { switch: Switch },
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum Switch {
    On,
    Off,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("sensor-server: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Done {
    let folder = cli.data.or_else(default_folder).ok_or("say where to keep the database, with --data")?;
    let mut store = Store::open(&folder.join("sensors.db")).map_err(|error| match error {
        store::Error::File(why) if why.kind() == ErrorKind::PermissionDenied && folder == Path::new(SERVICE_FOLDER) => {
            "the server is a service on this machine, so begin the command with sudo. For a server of your own, add --data".into()
        }
        error => Box::<dyn Error>::from(error),
    })?;
    match cli.command {
        Command::Run => serve(store),
        Command::Pair => pair(&mut store),
        Command::Devices { change: None } => list_devices(&store),
        Command::Devices { change: Some(Devices::Add { name }) } => add_device(&mut store, valid_name(&name)?),
        Command::Devices { change: Some(Devices::Remove { number }) } => found(store.remove_device(number)?, "device", number),
        Command::Mqtt { change: None } => show_mqtt(&store),
        Command::Mqtt { change: Some(change) } => change_mqtt(&mut store, change),
        Command::Apps { change: None } => list_apps(&store),
        Command::Apps { change: Some(Apps::Remove { number }) } => found(store.remove_app(number)?, "app", number),
        Command::Sensors { change: None } => list_sensors(&store),
        Command::Sensors { change: Some(change) } => change_sensor(&mut store, change),
        Command::Settings { change } => {
            if let Some(change) = change {
                change_setting(&mut store, change)?;
            }
            show_settings(&store)
        }
    }
}

/// Where the service keeps its data. Only its own user can look inside.
const SERVICE_FOLDER: &str =
    if cfg!(target_os = "macos") { "/Library/Application Support/Sensor-Server" } else { "/var/lib/sensor-server" };

/// Where systemd says, then where the service is if there is one, and otherwise where this system keeps a program's data.
fn default_folder() -> Option<PathBuf> {
    let folder = |name| std::env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    let service = || Some(PathBuf::from(SERVICE_FOLDER)).filter(|path| path.is_dir());
    folder("STATE_DIRECTORY").or_else(service).or_else(|| {
        if cfg!(target_os = "macos") {
            Some(folder("HOME")?.join("Library/Application Support/Sensor-Server"))
        } else {
            Some(folder("XDG_DATA_HOME").or_else(|| Some(folder("HOME")?.join(".local/share")))?.join("sensor-server"))
        }
    })
}

#[tokio::main]
async fn serve(store: Store) -> Done {
    let port = store.port()?;
    let listener = network::listen(port).map_err(|error| format!("can't listen on port {port}: {error}"))?;
    let store = Arc::new(Mutex::new(store));
    let mut stop = signal(SignalKind::terminate())?;
    say!("Sensor-Server is running on port {port}.");
    tokio::select! {
        ended = network::serve(listener, store.clone()) => match ended? {},
        () = announce::announce(store.clone(), port) => Ok(()),
        () = hear_devices(store.clone()) => Ok(()),
        () = mqtt::listen(store) => Ok(()),
        _ = tokio::signal::ctrl_c() => Ok(()),
        _ = stop.recv() => Ok(()),
    }
}

/// Keep the devices' port open while there is a device, and closed otherwise.
async fn hear_devices(store: Arc<Mutex<Store>>) {
    let any = || !network::lock(&store).devices().unwrap_or_default().is_empty();
    let until = async |wanted| {
        while any() != wanted {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    };
    loop {
        until(true).await;
        let port = network::lock(&store).device_port().unwrap_or_default();
        match network::listen(port) {
            Ok(listener) => tokio::select! {
                Err(error) = network::serve_devices(listener, store.clone()) => eprintln!("sensor-server: {error}"),
                () = until(false) => {}
            },
            Err(error) => {
                eprintln!("sensor-server: can't listen for devices on port {port}: {error}");
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        }
    }
}

fn list_devices(store: &Store) -> Done {
    let devices = store.devices()?;
    if devices.is_empty() {
        say!("No device sends readings in. `sensor-server devices add` makes an address for one.");
    }
    for device in devices {
        let heard = device.heard_at.map_or("not heard from yet".into(), |at| format!("last heard from at {}", when::instant(at)));
        say!("{:>4}  {}, {heard}\n      {}", device.number, device.name, device_address(store, &device.key)?);
    }
    Ok(())
}

fn add_device(store: &mut Store, name: &str) -> Done {
    let key = store.add_device(name)?;
    let port = store.device_port()?;
    say!("{name} can send its readings to:\n\n    {}\n", device_address(store, &key)?);
    say!("For an Ecowitt gateway or weather station, open its app or its web page, and turn on the customized upload:");
    say!(
        "    Protocol  Ecowitt\n    Server    {}",
        home::reachable_addresses(port)
            .first()
            .map_or("this machine's address", |a| { a.rsplit_once(':').map_or(a.as_str(), |(host, _)| host) })
    );
    say!("    Path      {}\n    Port      {port}\n    Interval  60 seconds\n", devices::path(&key));
    say!("Its sensors appear in `sensor-server sensors`, and `sensor-server sensors share` lets apps read them.");
    Ok(())
}

fn device_address(store: &Store, key: &str) -> Result<String, Box<dyn Error>> {
    let port = store.device_port()?;
    let host = home::reachable_addresses(port).first().cloned().unwrap_or_else(|| format!("localhost:{port}"));
    Ok(format!("http://{host}{}", devices::path(key)))
}

fn pair(store: &mut Store) -> Done {
    let port = store.port()?;
    let secret = code::new_secret();
    let code = code::make(&Identity::of(store)?.sha256(), &secret);
    let addresses = home::reachable_addresses(port);
    let link = code::link(&code, &addresses);
    let before = store.apps()?.last().map_or(0, |app| app.number);
    store.show_secret(&secret, when::now())?;
    let picture = QrCode::new(&link)?.render::<Dense1x2>().dark_color(Dense1x2::Light).light_color(Dense1x2::Dark).build();
    say!("{picture}\n\nScan this with the app, or type the code:\n\n    {code}\n\n{link}\n");
    if !addresses.is_empty() {
        say!("This server's addresses: {}", addresses.join(", "));
    }
    if !is_running(port) {
        say!("The server isn't running yet. Start it with `sensor-server run`.");
    }
    say!("The code works once, for five minutes. Waiting for the app.");
    while store.is_showing(&secret, when::now())? {
        std::thread::sleep(Duration::from_millis(500));
    }
    match store.apps()?.into_iter().find(|app| app.number > before) {
        Some(app) => {
            say!("Paired with {}.", app.name);
            Ok(())
        }
        None => Err("no app paired. Run `sensor-server pair` for a new code".into()),
    }
}

fn is_running(port: u16) -> bool {
    TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(1)).is_ok()
}

fn show_mqtt(store: &Store) -> Done {
    let Some(broker) = store.broker()? else {
        say!("No MQTT broker. `sensor-server mqtt broker` says where one is.");
        return Ok(());
    };
    let user = broker.login.map_or(String::new(), |(user, _)| format!(", as {user}"));
    say!("Broker  {}, port {}{user}", broker.host, broker.port);
    let topics = store.topics()?;
    let state = match store.broker_state()? {
        _ if topics.is_empty() => "waits for a topic. `sensor-server mqtt add` names one".into(),
        _ if !is_running(store.port()?) => "the server isn't running".into(),
        state => state.unwrap_or_else(|| "not connected yet".into()),
    };
    say!("State   {state}");
    if let Some(at) = store.broker_heard_at()? {
        say!("Heard   a reading at {}", when::instant(at));
    }
    for topic in topics {
        say!("{:>4}  {}", topic.number, describe(&topic));
    }
    Ok(())
}

fn describe(topic: &Topic) -> String {
    let reads = topic.reads.iter().map(|read| {
        let field = read.field.as_ref().map_or("the message".into(), |field| format!("`{field}`"));
        format!("{} from {field} in {}", read.measure.name(), read.unit.name())
    });
    let reads = reads.collect::<Vec<_>>().join(", ");
    let sensor = topic.sensor.as_ref().map_or(String::new(), |name| format!(", for the sensor {name}"));
    format!("{}{sensor}: {}", topic.filter, if reads.is_empty() { "the fields it knows" } else { &reads })
}

fn change_mqtt(store: &mut Store, change: Mqtt) -> Done {
    match change {
        Mqtt::Broker { host, port, user } => {
            if host.is_empty() || host.chars().any(|c| c.is_control() || c.is_whitespace() || c == '/') {
                return Err("the host is a name or an address, without `mqtt://`".into());
            }
            let login = user.map(|user| Ok::<_, Box<dyn Error>>((user, password()?))).transpose()?;
            store.set_broker(Some(&Broker { host, port, login }))?;
        }
        Mqtt::Forget => store.set_broker(None)?,
        Mqtt::Remove { number } => found(store.remove_topic(number)?, "topic", number)?,
        Mqtt::Add { topic, read, sensor } => {
            if !messages::is_filter(&topic) {
                return Err("this isn't a topic. `+` stands for one level, and `#`, at the end, for all that follow".into());
            }
            if (1..read.len()).any(|n| read[..n].iter().any(|before| before.measure == read[n].measure)) {
                return Err("a sensor measures each thing once".into());
            }
            let sensor = sensor.as_deref().map(valid_name).transpose()?;
            store.add_topic(&topic, sensor, &read)?;
        }
    }
    show_mqtt(store)
}

/// From the terminal without showing it, or from a pipe.
fn password() -> std::io::Result<String> {
    if std::io::stdin().is_terminal() {
        return rpassword::prompt_password("Password: ");
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

/// `rain=rain_mm:in`: a measure, the field that holds it, and its unit. The last two can be left out.
fn to_read(text: &str) -> Result<Read, String> {
    let (name, rest) = text.split_once('=').map_or((text, None), |(name, rest)| (name, Some(rest)));
    // A field's name can hold a colon, so only a unit counts as one.
    let unit_of = |text: &str| text.rsplit_once(':').and_then(|(before, unit)| Some((before.to_owned(), Unit::named(unit)?)));
    let (name, field, unit) = match rest {
        None => unit_of(name).map_or((name.to_owned(), None, None), |(name, unit)| (name, None, Some(unit))),
        Some(rest) => {
            let (field, unit) = unit_of(rest).map_or((rest.to_owned(), None), |(field, unit)| (field, Some(unit)));
            (name.to_owned(), Some(field).filter(|field| !field.is_empty()), unit)
        }
    };
    let measure = measure(&name)?;
    let unit = unit.unwrap_or(Unit::usual(measure));
    if !unit.fits(measure) {
        let units: Vec<&str> = Unit::ALL.into_iter().filter(|unit| unit.fits(measure)).map(Unit::name).collect();
        return Err(format!("{name} comes in {}", units.join(", or ")));
    }
    Ok(Read { measure, field, unit })
}

fn list_apps(store: &Store) -> Done {
    let apps = store.apps()?;
    if apps.is_empty() {
        say!("No app is paired. `sensor-server pair` lets one in.");
    }
    for app in apps {
        say!("{:>4}  {}, since {}", app.number, app.name, when::instant(app.paired_at));
    }
    Ok(())
}

fn list_sensors(store: &Store) -> Done {
    let sensors = store.sensors()?;
    if sensors.is_empty() {
        say!("No sensor has reported yet.");
    }
    for sensor in sensors {
        let from = match sensor.source.strip_prefix(BROKER).and_then(|part| part.split_once('/')) {
            Some((_, topic)) => format!("MQTT, {topic}"),
            None => format!("device {}", sensor.source.replacen('/', " ", 1).trim()),
        };
        let shared = if sensor.shared { "shared" } else { "not shared" };
        say!("{:>4}  {}, {shared}, from {from}", sensor.number, sensor.name);
        if sensor.battery.as_deref() == Some("low") {
            say!("      The battery is low.");
        }
        show_measures(store, &sensor)?;
    }
    Ok(())
}

fn show_measures(store: &Store, sensor: &Sensor) -> Done {
    let latest = store.latest(sensor.number, when::now())?;
    for &measure in &sensor.measures {
        let (unit, digits) = measure.for_people();
        let value = latest.as_ref().and_then(|latest| Some((latest, latest.values.iter().find(|(m, _)| *m == measure)?.1)));
        let value = value.map_or("no value in the latest reading".into(), |(latest, value)| {
            format!("{} {unit} at {}", decimal(value, digits), when::instant(latest.at))
        });
        let correction = store.correction(sensor.number, measure)?;
        let corrected = if correction == Correction::NONE {
            String::new()
        } else {
            format!(", corrected: times {}, plus {} {unit}", decimal(correction.scale_ppm, 6), decimal(correction.offset, digits))
        };
        say!("      {}: {value}{corrected}", measure.name());
    }
    Ok(())
}

fn change_sensor(store: &mut Store, change: Sensors) -> Done {
    match change {
        Sensors::Rename { number, name } => found(store.rename_sensor(number, valid_name(&name)?)?, "sensor", number),
        Sensors::Hide { number } => found(store.share_sensor(number, false)?, "sensor", number),
        Sensors::Share { number } => {
            if !store.share_sensor(number, true)? {
                found(store.sensors()?.iter().any(|sensor| sensor.number == number), "sensor", number)?;
                return Err(format!("{MOST_SHARED} sensors are shared already, which is the most").into());
            }
            Ok(())
        }
        Sensors::Replace { old, new } => {
            if store.replace_sensor(old, new)? {
                say!("Sensor {old} carries on with the device of sensor {new}, which is gone from the list.");
                return Ok(());
            }
            Err("both numbers must be in the list of sensors, and differ".into())
        }
        Sensors::Delete { number, yes } => {
            if !yes {
                return Err(format!("this deletes every reading of sensor {number} for good. Add --yes to do it").into());
            }
            found(store.delete_sensor(number)?, "sensor", number)
        }
        Sensors::Correct { number, measure, by } => {
            let (unit, digits) = measure.for_people();
            let scale_ppm = parse_decimal(&by.scale, 6).filter(|scale| (1..=1_000_000_000).contains(scale));
            let scale_ppm = scale_ppm.ok_or("the scale is a number above 0 and up to 1000, with at most 6 decimals")?;
            let offset = parse_decimal(&by.offset, digits).filter(|offset| offset.abs() <= measure.limits().1);
            let offset = offset.ok_or_else(|| format!("the offset is a number in {unit}, with at most {digits} decimals"))?;
            if measure == Measure::Rain && offset != 0 {
                return Err("rain adds up over a day, so correct it with --scale alone".into());
            }
            let known = store.correct(number, measure, Correction { scale_ppm, offset })?;
            if !known {
                return Err(format!("there is no sensor {number} that measures {}", measure.name()).into());
            }
            Ok(())
        }
    }
}

fn change_setting(store: &mut Store, change: Settings) -> Done {
    match change {
        Settings::Name { name } => store.set("name", valid_name(&name)?)?,
        Settings::Port { port } => store.set("port", port)?,
        Settings::DevicePort { port } => store.set("device_port", port)?,
        Settings::Announce { switch } => store.set("announce", switch == Switch::On)?,
        Settings::Outside { switch } => store.set("outside", switch == Switch::On)?,
    }
    Ok(())
}

fn show_settings(store: &Store) -> Done {
    let switch = |on| if on { "on" } else { "off" };
    say!("name         {}", store.name()?);
    say!("port         {}", store.port()?);
    say!("device-port  {}", store.device_port()?);
    say!("announce     {}", switch(store.announce()?));
    say!("outside      {}", switch(store.outside()?));
    Ok(())
}

fn found(found: bool, what: &str, number: i64) -> Done {
    if found { Ok(()) } else { Err(format!("there is no {what} {number}").into()) }
}

fn valid_name(name: &str) -> Result<&str, &'static str> {
    if api::is_name(name) { Ok(name) } else { Err("a name is one line of 1 to 100 characters") }
}

fn measure(name: &str) -> Result<Measure, String> {
    Measure::named(name).ok_or_else(|| format!("one of {}", Measure::ALL.map(Measure::name).join(", ")))
}
