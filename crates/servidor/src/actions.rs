//! Datos para las órdenes sobre los equipos: programas permitidos (F-009) y direcciones
//! físicas para encenderlos (F-011). Son archivos de texto en la carpeta de datos.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::Path;
use std::process::Command;

use aula_protocolo::names;

const PROGRAMS: &str = "programas.txt";
const MACS: &str = "equipos-mac.txt";
const DEFAULT_PROGRAMS: &str =
    "# Programas que el docente puede abrir en los equipos: Nombre = programa\r
# El programa es un nombre (notepad.exe) o la ruta completa en el equipo del alumno.\r
Bloc de notas = notepad.exe\r
Calculadora = calc.exe\r
Paint = mspaint.exe\r
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    pub path: String,
}

/// Lista del aula. Se crea con ejemplos la primera vez y se lee en cada uso, así
/// el docente la edita sin reiniciar. Las líneas no válidas se ignoran.
pub fn programs(data: &Path) -> io::Result<Vec<Program>> {
    let file = data.join(PROGRAMS);
    match std::fs::File::create_new(&file) {
        Ok(mut new) => new.write_all(DEFAULT_PROGRAMS.as_bytes())?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    // El Bloc de notas puede guardar con marca de orden de bytes.
    let text = std::fs::read_to_string(file)?;
    Ok(text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .filter_map(|(name, path)| {
            let name = name.trim();
            let path = names::program(path.trim().trim_matches('"'))?;
            (!name.is_empty()).then(|| Program {
                name: name.to_owned(),
                path: path.to_owned(),
            })
        })
        .collect())
}

/// Dirección que escribió el docente, completada con `https` si no trae esquema.
pub fn web_address(text: &str) -> Option<String> {
    let text = text.trim();
    let full = if text.contains("://") {
        text.to_owned()
    } else {
        format!("https://{text}")
    };
    names::web_url(&full).is_some().then_some(full)
}

pub type Mac = [u8; 6];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Card {
    pub mac: Mac,
    pub ip: Ipv4Addr,
}

fn parse_mac(text: &str) -> Option<Mac> {
    let mut mac = [0; 6];
    let mut parts = text.split(['-', ':']);
    for byte in &mut mac {
        let part = parts.next().filter(|p| p.len() == 2)?;
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    (parts.next().is_none() && mac != [0; 6] && mac != [0xff; 6]).then_some(mac)
}

/// Busca la MAC de `ip` en la salida de `arp -a` o en `/proc/net/arp`.
fn find_mac(table: &str, ip: Ipv4Addr) -> Option<Mac> {
    let ip = ip.to_string();
    table.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        words.any(|w| w == ip).then(|| words.find_map(parse_mac))?
    })
}

/// MAC de un equipo de la misma red con el que se acaba de hablar. Bloquea.
pub(crate) fn lookup(address: IpAddr) -> Option<Card> {
    let ip = match address {
        IpAddr::V4(ip) => ip,
        IpAddr::V6(ip) => ip.to_ipv4_mapped()?,
    };
    let table = if cfg!(windows) {
        let root = std::env::var_os("SystemRoot")?;
        let mut command = Command::new(Path::new(&root).join("System32").join("arp.exe"));
        command.args(["-a", &ip.to_string()]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        String::from_utf8_lossy(&command.output().ok()?.stdout).into_owned()
    } else {
        std::fs::read_to_string("/proc/net/arp").ok()?
    };
    find_mac(&table, ip).map(|mac| Card { mac, ip })
}

/// Equipos conocidos y su tarjeta de red.
pub fn cards(data: &Path) -> BTreeMap<String, Card> {
    let text = std::fs::read_to_string(data.join(MACS)).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let host = fields.next()?.to_owned();
            let mac = parse_mac(fields.next()?)?;
            let ip = fields.next()?.trim().parse().ok()?;
            Some((host, Card { mac, ip }))
        })
        .collect()
}

pub(crate) fn save_cards(data: &Path, cards: &BTreeMap<String, Card>) -> io::Result<()> {
    let text: String = cards
        .iter()
        .map(|(host, card)| {
            let mac: Vec<String> = card.mac.iter().map(|b| format!("{b:02X}")).collect();
            format!("{host}\t{}\t{}\n", mac.join("-"), card.ip)
        })
        .collect();
    let part = data.join(".equipos-mac.part");
    std::fs::write(&part, text)?;
    std::fs::rename(part, data.join(MACS))
}

/// Paquete de encendido por red: seis `FF` y dieciséis veces la MAC.
fn magic(mac: Mac) -> Vec<u8> {
    let mut packet = vec![0xff; 6];
    packet.extend(mac.repeat(16));
    packet
}

/// Difunde el paquete en la red local. No hay forma de saber si el equipo arrancó.
pub(crate) fn wake(card: Card) -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    let packet = magic(card.mac);
    let [a, b, c, _] = card.ip.octets();
    // La difusión general sale por una sola tarjeta; la de la subred cubre el resto.
    let results = [Ipv4Addr::BROADCAST, Ipv4Addr::new(a, b, c, 255)]
        .map(|to| socket.send_to(&packet, (to, 9)));
    match results {
        [Err(e), Err(_)] => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mac_is_found_and_the_wake_packet_is_well_formed() {
        let ip = Ipv4Addr::new(10, 0, 0, 5);
        let windows =
            "Interfaz: 10.0.0.1 --- 0x4\r\n  Direccion de Internet   Direccion fisica\r\n  \
                       10.0.0.50             11-11-11-11-11-11     dinamico\r\n  \
                       10.0.0.5              aa-bb-cc-01-02-03     dinamico\r\n";
        let linux = "10.0.0.5  0x1  0x2  aa:bb:cc:01:02:03  *  eth0\n";
        let mac = [0xaa, 0xbb, 0xcc, 1, 2, 3];
        assert_eq!(find_mac(windows, ip), Some(mac));
        assert_eq!(find_mac(linux, ip), Some(mac));
        assert_eq!(find_mac(windows, Ipv4Addr::new(10, 0, 0, 9)), None);
        let packet = magic(mac);
        assert_eq!(packet.len(), 102);
        assert_eq!(packet[..6], [0xff; 6]);
        assert_eq!(packet[96..], mac);

        let dir = tempfile::tempdir().unwrap();
        let cards_in = BTreeMap::from([("pc-01".to_owned(), Card { mac, ip })]);
        save_cards(dir.path(), &cards_in).unwrap();
        assert_eq!(cards(dir.path()), cards_in);
    }

    #[test]
    fn the_program_list_is_created_and_only_keeps_valid_lines() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(programs(dir.path()).unwrap().len(), 3);
        std::fs::write(
            dir.path().join(PROGRAMS),
            "\u{feff}Editor = \"C:\\Apps\\e.exe\"\nMalo = ..\\x.exe\n# C = c.exe\n = d.exe\n",
        )
        .unwrap();
        let list = programs(dir.path()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].path, r"C:\Apps\e.exe");

        assert_eq!(web_address(" unsa.edu.pe ").unwrap(), "https://unsa.edu.pe");
        assert_eq!(web_address("file:///c:/x"), None);
        assert_eq!(web_address(""), None);
    }
}
