// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pairing codes and the secrets in them.

use aws_lc_rs::rand;
use data_encoding::HEXLOWER;

/// Crockford's base 32: no I, L, O, or U.
const SYMBOLS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// How many symbols a secret has. Each is five random bits.
pub const SECRET_SYMBOLS: usize = 8;

/// A new secret: 40 random bits.
pub fn new_secret() -> String {
    to_symbols(&random::<5>())
}

/// A new key for a device's address: 80 random bits.
pub fn new_key() -> String {
    to_symbols(&random::<10>())
}

/// `N` random bytes.
pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    rand::fill(&mut bytes).expect("the system gives random bytes");
    bytes
}

/// A random UUID, version 4.
pub fn new_uuid() -> String {
    let mut bytes = random::<16>();
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex = HEXLOWER.encode(&bytes);
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

/// Whether this could be the secret of a code.
pub fn is_secret(text: &str) -> bool {
    text.len() == SECRET_SYMBOLS && text.bytes().all(|symbol| SYMBOLS.contains(&symbol))
}

/// The code for a certificate, by its SHA-256, and a secret.
pub fn make(certificate: &[u8; 32], secret: &str) -> String {
    let mut symbols = to_symbols(&certificate[..10]) + secret;
    symbols.push(check_symbol(&symbols));
    let groups: Vec<&str> = (0..symbols.len()).step_by(5).map(|at| &symbols[at..at + 5]).collect();
    groups.join("-")
}

/// The link for a QR code, with each address of the server.
pub fn link(code: &str, addresses: &[String]) -> String {
    let mut query = form_urlencoded::Serializer::new(String::new());
    query.append_pair("code", code);
    for address in addresses {
        query.append_pair("at", address);
    }
    format!("home-sensors://pair?{}", query.finish())
}

/// Five bits to a symbol, the highest first. The bits must come out even.
fn to_symbols(bytes: &[u8]) -> String {
    let bit = |at: usize| bytes[at / 8] >> (7 - at % 8) & 1;
    (0..bytes.len() * 8).step_by(5).map(|at| SYMBOLS[(at..at + 5).fold(0, |n, at| n * 2 + usize::from(bit(at)))] as char).collect()
}

/// The Luhn algorithm in base 32. It catches every single wrong symbol.
fn check_symbol(symbols: &str) -> char {
    let mut total = 0;
    for (place, symbol) in symbols.bytes().rev().enumerate() {
        let value = SYMBOLS.iter().position(|&s| s == symbol).expect("a symbol") * if place % 2 == 0 { 2 } else { 1 };
        total += value / 32 + value % 32;
    }
    SYMBOLS[(32 - total % 32) % 32] as char
}
