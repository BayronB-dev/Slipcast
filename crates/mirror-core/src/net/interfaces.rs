//! Direcciones de este equipo por las que otro puede encontrarlo.

use socket2::{Domain, Socket, Type};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Interface {
    pub ip: IpAddr,
    pub prefix: u8,
    /// Solo donde se puede enviar a todos los equipos de la red.
    pub broadcast: Option<Ipv4Addr>,
    pub mac: Option<[u8; 6]>,
    /// El número con el que la conoce el sistema; 0 si no se sabe o si es una VPN.
    pub index: u32,
}

impl Interface {
    pub fn loopback() -> Self {
        Self { ip: Ipv4Addr::LOCALHOST.into(), prefix: 8, broadcast: None, mac: None, index: 0 }
    }

    /// Si `other` está en la misma red.
    pub fn is_neighbor(&self, other: IpAddr) -> bool {
        let differs = match (self.ip, other) {
            (IpAddr::V4(a), IpAddr::V4(b)) => {
                (a.to_bits() ^ b.to_bits()).checked_shr(32u32.saturating_sub(self.prefix.into()))
            }
            (IpAddr::V6(a), IpAddr::V6(b)) => {
                let differs =
                    (a.to_bits() ^ b.to_bits()).checked_shr(128u32.saturating_sub(self.prefix.into()));
                differs.map(|bits| u32::from(bits != 0))
            }
            _ => return false,
        };
        self.prefix > 0 && differs.unwrap_or(0) == 0
    }
}

/// Solo tiene sentido dentro de una red doméstica o de este equipo.
pub(crate) fn is_private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_loopback() || ip.is_unicast_link_local(),
    }
}

/// Direcciones útiles, la preferida primero: el cable antes que el Wi-Fi, y al final lo
/// demás. Quedan fuera las redes virtuales (Hyper-V, WSL) y los túneles, salvo que por
/// ahí se salga a internet.
pub(crate) fn list() -> Vec<Interface> {
    let all = if_addrs::get_if_addrs().unwrap_or_else(|e| {
        log::warn!("no se pudieron leer las direcciones de red: {e}");
        Vec::new()
    });
    let internet = [SocketAddr::from(([1, 1, 1, 1], 53)), "[2606:4700:4700::1111]:53".parse().unwrap()];
    let exits = internet.map(own_ip_towards);
    let mut found: Vec<(u8, Interface)> = all
        .iter()
        .filter(|i| i.oper_status != if_addrs::IfOperStatus::Down && !i.is_loopback() && !i.is_link_local())
        .filter_map(|i| {
            let ip = i.ip();
            let rank = rank(i).or(exits.contains(&Some(ip)).then_some(3))?;
            let (prefix, broadcast) = match &i.addr {
                if_addrs::IfAddr::V4(v4) => (v4.prefixlen, v4.broadcast.filter(|_| v4.prefixlen < 31)),
                if_addrs::IfAddr::V6(v6) => (v6.prefixlen, None),
            };
            let mac = i.mac_addr.map(|mac| mac.octets()).filter(|mac| *mac != [0; 6]);
            // Una virtual por la que se sale a internet. En Windows puede ser la de Hyper-V.
            let vpn = cfg!(unix) && rank == 3;
            let index = i.index.filter(|_| !vpn).unwrap_or(0);
            Some((rank, Interface { ip, prefix, broadcast, mac, index }))
        })
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, interface)| interface).collect()
}

/// Con qué dirección propia se llega a `target`. No envía nada.
fn own_ip_towards(target: SocketAddr) -> Option<IpAddr> {
    let socket = Socket::new(Domain::for_address(target), Type::DGRAM, None).ok()?;
    socket.connect(&target.into()).ok()?;
    socket.local_addr().ok()?.as_socket().map(|addr| addr.ip())
}

/// Orden de preferencia, o `None` si no es una red física.
#[cfg(windows)]
fn rank(interface: &if_addrs::Interface) -> Option<u8> {
    use windows::Win32::NetworkManagement::IpHelper::*;
    let mut row = MIB_IF_ROW2 { InterfaceIndex: interface.index?, ..Default::default() };
    // SAFETY: `row` indica qué interfaz se busca y recibe el resultado.
    unsafe { GetIfEntry2(&mut row) }.ok().ok()?;
    // Primer bit de InterfaceAndOperStatusFlags: HardwareInterface.
    let hardware = row.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
    match row.Type {
        // Incluye la zona Wi-Fi que crea el propio Windows, que no figura como física.
        IF_TYPE_IEEE80211 => Some(1),
        IF_TYPE_ETHERNET_CSMACD if hardware => Some(0),
        _ => hardware.then_some(2),
    }
}

/// Android no dice de qué tipo es cada una, pero los nombres son siempre los mismos.
#[cfg(unix)]
fn rank(interface: &if_addrs::Interface) -> Option<u8> {
    let starts = |names: &[&str]| names.iter().any(|name| interface.name.starts_with(name));
    match () {
        _ if starts(&["eth", "rndis", "usb", "ncm"]) => Some(0),
        _ if starts(&["wlan", "swlan", "ap", "p2p"]) => Some(1),
        _ if starts(&["tun", "ppp", "dummy", "ifb"]) => None,
        _ => Some(2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interface(ip: &str, prefix: u8) -> Interface {
        Interface { ip: ip.parse().unwrap(), prefix, broadcast: None, mac: None, index: 0 }
    }

    #[test]
    fn reconoce_a_los_vecinos_de_red() {
        for (own, prefix, other, neighbor) in [
            ("192.168.1.5", 24, "192.168.1.77", true),
            ("192.168.1.5", 24, "192.168.2.77", false),
            ("10.0.0.1", 8, "10.200.3.4", true),
            ("10.0.0.1", 32, "10.0.0.1", true),
            ("10.0.0.1", 32, "10.0.0.2", false),
            ("10.0.0.1", 0, "8.8.8.8", false),
            ("127.0.0.1", 8, "127.0.0.1", true),
            ("fd00:1:2:3::1", 64, "fd00:1:2:3:9::1", true),
            ("fd00:1:2:3::1", 64, "fd00:1:2:4::1", false),
            ("192.168.1.5", 24, "fd00::1", false),
        ] {
            let found = interface(own, prefix).is_neighbor(other.parse().unwrap());
            assert_eq!(found, neighbor, "{own}/{prefix} y {other}");
        }
    }

    #[test]
    fn distingue_lo_domestico_de_lo_publico() {
        let private = ["192.168.1.5", "10.1.2.3", "172.20.0.1", "127.0.0.1", "fd00::1", "::ffff:10.0.0.1"];
        let public = ["8.8.8.8", "100.64.0.1", "172.32.0.1", "2001:db8::1", "::ffff:8.8.8.8"];
        assert!(private.iter().all(|ip| is_private(ip.parse().unwrap())));
        assert!(!public.iter().any(|ip| is_private(ip.parse().unwrap())));
    }

    #[test]
    fn las_direcciones_de_este_equipo_son_utiles_y_no_se_repiten() {
        let found = list();
        for (i, own) in found.iter().enumerate() {
            assert!(!own.ip.is_loopback() && !own.ip.is_unspecified() && own.prefix > 0, "{own:?}");
            assert!(own.is_neighbor(own.ip) && own.index > 0, "{own:?}");
            assert!(found[..i].iter().all(|other| other.ip != own.ip));
            if let (IpAddr::V4(ip), Some(all)) = (own.ip, own.broadcast) {
                assert!(own.is_neighbor(all.into()) && ip != all, "{own:?}");
            }
        }
    }
}
