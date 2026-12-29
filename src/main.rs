// SPDX-License-Identifier: MIT OR Apache-2.0
//! The commands that an owner types. They change the same file that the running server reads, so each one counts at
//! once, and nobody can reach them over the network.

use std::error::Error;
use std::net::{Ipv4Addr, TcpStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};
use qrcode::QrCode;
use qrcode::render::unicode::Dense1x2;
use tokio::signal::unix::{SignalKind, signal};

use sensor_server::measure::{Correction, Measure, decimal, parse_decimal};
use sensor_server::network::Identity;
use sensor_server::store::{MOST_SHARED, Sensor, Store};
use sensor_server::{announce, api, code, devices, home, network, when};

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
    let mut store = Store::open(&folder.join("sensors.db"))?;
    match cli.command {
        Command::Run => serve(store),
        Command::Pair => pair(&mut store),
        Command::Devices { change: None } => list_devices(&store),
        Command::Devices { change: Some(Devices::Add { name }) } => add_device(&mut store, valid_name(&name)?),
        Command::Devices { change: Some(Devices::Remove { number }) } => found(store.remove_device(number)?, "device", number),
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

/// Where systemd says, and otherwise where this system keeps a program's data.
fn default_folder() -> Option<PathBuf> {
    let folder = |name| std::env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    folder("STATE_DIRECTORY").or_else(|| {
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
    println!("Sensor-Server is running on port {port}.");
    tokio::select! {
        ended = network::serve(listener, store.clone()) => match ended? {},
        () = announce::announce(store.clone(), port) => Ok(()),
        () = hear_devices(store) => Ok(()),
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
        println!("No device sends readings in. `sensor-server devices add` makes an address for one.");
    }
    for device in devices {
        let heard = device.heard_at.map_or("not heard from yet".into(), |at| format!("last heard from at {}", when::instant(at)));
        println!("{:>4}  {}, {heard}\n      {}", device.number, device.name, device_address(store, &device.key)?);
    }
    Ok(())
}

fn add_device(store: &mut Store, name: &str) -> Done {
    let key = store.add_device(name)?;
    let port = store.device_port()?;
    println!("{name} can send its readings to:\n\n    {}\n", device_address(store, &key)?);
    println!("For an Ecowitt gateway or weather station, open its app or its web page, and turn on the customized upload:");
    println!(
        "    Protocol  Ecowitt\n    Server    {}",
        home::reachable_addresses(port)
            .first()
            .map_or("this machine's address", |a| { a.rsplit_once(':').map_or(a.as_str(), |(host, _)| host) })
    );
    println!("    Path      {}\n    Port      {port}\n    Interval  60 seconds\n", devices::path(&key));
    println!("Its sensors appear in `sensor-server sensors`, and `sensor-server sensors share` lets apps read them.");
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
    println!("{picture}\n\nScan this with the app, or type the code:\n\n    {code}\n\n{link}\n");
    if !addresses.is_empty() {
        println!("This server's addresses: {}", addresses.join(", "));
    }
    if TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(1)).is_err() {
        println!("The server isn't running yet. Start it with `sensor-server run`.");
    }
    println!("The code works once, for five minutes. Waiting for the app.");
    while store.is_showing(&secret, when::now())? {
        std::thread::sleep(Duration::from_millis(500));
    }
    match store.apps()?.into_iter().find(|app| app.number > before) {
        Some(app) => {
            println!("Paired with {}.", app.name);
            Ok(())
        }
        None => Err("no app paired. Run `sensor-server pair` for a new code".into()),
    }
}

fn list_apps(store: &Store) -> Done {
    let apps = store.apps()?;
    if apps.is_empty() {
        println!("No app is paired. `sensor-server pair` lets one in.");
    }
    for app in apps {
        println!("{:>4}  {}, since {}", app.number, app.name, when::instant(app.paired_at));
    }
    Ok(())
}

fn list_sensors(store: &Store) -> Done {
    let sensors = store.sensors()?;
    if sensors.is_empty() {
        println!("No sensor has reported yet.");
    }
    for sensor in sensors {
        let from = sensor.source.replacen('/', " ", 1);
        let shared = if sensor.shared { "shared" } else { "not shared" };
        println!("{:>4}  {}, {shared}, from device {}", sensor.number, sensor.name, from.trim());
        if sensor.battery.as_deref() == Some("low") {
            println!("      The battery is low.");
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
        println!("      {}: {value}{corrected}", measure.name());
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
                println!("Sensor {old} carries on with the device of sensor {new}, which is gone from the list.");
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
    println!("name         {}", store.name()?);
    println!("port         {}", store.port()?);
    println!("device-port  {}", store.device_port()?);
    println!("announce     {}", switch(store.announce()?));
    println!("outside      {}", switch(store.outside()?));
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
