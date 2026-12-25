//! Un televisor no tiene dónde enchufar el cable ni cámara para leer el código: se llega a él con la
//! depuración inalámbrica de Android 11 o posterior. Primero acepta a este PC con el código que
//! enseña, después dice por dónde conectar y desde ahí todo sigue como por cable.

use crate::adb::Adb;
use crate::handset::Handset;
use crate::{mdns, Cable, CableError, Cancel, Phone};
use std::net::SocketAddrV4;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// Lo que copió la persona de la pantalla del televisor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Television {
    pub address: SocketAddrV4,
    /// Sin él, uno que ya aceptó a este PC. Vale una sola vez y mientras se vea en la pantalla.
    pub code: Option<String>,
}

impl Television {
    /// Comprueba lo escrito antes de usarlo. Los espacios de más no estorban.
    pub fn parse(address: &str, code: Option<&str>) -> Result<Self, CableError> {
        let tidy = |text: &str| text.split_whitespace().collect::<String>();
        let address: SocketAddrV4 = tidy(address).parse().map_err(|_| CableError::BadAddress)?;
        let ip = address.ip();
        // Un televisor de casa: con cualquier otra, este PC llamaría a un desconocido de internet.
        if address.port() == 0 || !(ip.is_private() || ip.is_link_local() || ip.is_loopback()) {
            return Err(CableError::BadAddress);
        }
        let code = code.map(tidy);
        let good = |code: &String| code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit());
        if code.as_ref().is_some_and(|code| !good(code)) {
            return Err(CableError::BadCode);
        }
        Ok(Self { address, code })
    }
}

impl Cable {
    /// Como [`open`](Self::open), para un televisor: no mira el USB, así que el celular que esté
    /// enchufado sigue libre para otros programas.
    pub fn open_by_network(adb: &Path, data_dir: &Path, cancel: &AtomicBool) -> Result<Self, CableError> {
        Ok(Self::with(Adb::open(adb, data_dir, false, Cancel(cancel))?))
    }

    /// Hace que el televisor acepte a este PC. Devuelve cómo se anuncia en la red, si lo dice, para
    /// [`reach`](Self::reach). Desde entonces no hace falta otro código.
    pub fn accept(&self, tv: &Television, cancel: &AtomicBool) -> Result<Option<String>, CableError> {
        match &tv.code {
            Some(code) => self.adb.pair(tv.address, code, Cancel(cancel)),
            None => Ok(None),
        }
    }

    /// Se conecta con un televisor que ya aceptó a este PC. Si no contesta por dónde, el error es
    /// [`CableError::NoPort`] y basta con repetir con la otra dirección que enseña y sin código.
    pub fn reach(
        &self,
        tv: &Television,
        name: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<Phone, CableError> {
        let cancel = Cancel(cancel);
        // Sin código puede ser ya la dirección buena, o la de un intento anterior, que no lo es.
        let direct = match tv.code {
            None => self.adb.connect(tv.address, cancel),
            Some(_) => Err(CableError::NoPort),
        };
        let address = match direct {
            Ok(()) => tv.address,
            Err(CableError::Cancelled) => return Err(CableError::Cancelled),
            Err(why) => {
                let ip = *tv.address.ip();
                let port = mdns::find_port(ip, name, self.mdns_port, cancel)?.ok_or(why)?;
                let address = SocketAddrV4::new(ip, port);
                self.adb.connect(address, cancel)?;
                address
            }
        };
        let serial = address.to_string();
        let phone = Handset { adb: &self.adb, serial: &serial, cancel };
        phone.wait_ready()?;
        let about = phone.describe()?.ok_or(CableError::Disconnected)?;
        // Convertir en ayudante el celular de todos los días lo dejaría sin poder manejar el PC.
        if !phone.is_television()? {
            return Err(CableError::NotTelevision(about.model));
        }
        Ok(about)
    }

    /// Otro puerto donde preguntar, para las pruebas.
    #[doc(hidden)]
    pub fn asking_at(mut self, mdns_port: u16) -> Self {
        self.mdns_port = mdns_port;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn se_entiende_lo_que_copia_la_persona() {
        let parse = |address: &str, code: &str| Television::parse(address, Some(code));
        let good = parse("192.168.1.86:37205", "482924").unwrap();
        assert_eq!(
            (good.address.to_string().as_str(), good.code.as_deref()),
            ("192.168.1.86:37205", Some("482924"))
        );
        assert_eq!(parse(" 192.168.1.86 : 37205 ", "482 924").unwrap(), good);
        assert_eq!(parse("10.0.0.7:1", "000000").unwrap().code.as_deref(), Some("000000"));
        assert_eq!(Television::parse("172.16.4.2:40001", None).unwrap().code, None);

        for address in [
            "",
            "192.168.1.86",
            "192.168.1.86:",
            "192.168.1.86:0",
            "192.168.1.86:70000",
            "192.168.1.300:37205",
            "192.168.1:37205",
            "tele:37205",
            "192.168.1.86:37205:1",
            "[fe80::1]:37205",
            "-H 10.0.0.7:1",
            // De internet: no es un televisor de casa.
            "8.8.8.8:37205",
            "172.32.0.1:37205",
            "0.0.0.0:37205",
            "255.255.255.255:37205",
            "224.0.0.251:5353",
        ] {
            assert_eq!(parse(address, "482924"), Err(CableError::BadAddress), "{address}");
        }
        for code in ["", "48292", "4829244", "48292a", "４８２９２４", "-48292"] {
            assert_eq!(parse("192.168.1.86:37205", code), Err(CableError::BadCode), "{code}");
        }
    }
}
