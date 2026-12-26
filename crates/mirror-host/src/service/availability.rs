//! Que Windows no suspenda solo este PC mientras alguien cuente con él.
//!
//! Es una petición, como la que hace un reproductor de video: no cambia el plan de energía, y desaparece con
//! el servicio. El botón, la tapa y «Suspender» siguen mandando, y la pantalla se apaga cuando toque.

use crate::win::{os_error, own, raw};
use mirror_proto::Language;
use std::io;
use std::os::windows::io::OwnedHandle;
use windows::core::PWSTR;
use windows::Win32::System::Power::{
    GetSystemPowerStatus, PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    SYSTEM_POWER_STATUS,
};
use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};

/// Lo que enseña `powercfg /requests`, sea quien sea quien lo ejecute.
fn why() -> &'static str {
    Language::of_machine().pick(
        "Slipcast mantiene este PC disponible para tus dispositivos",
        "Slipcast is keeping this PC available for your devices",
    )
}

/// Mientras exista, este PC no se duerme solo. Windows la da por terminada si alguien lo suspende a mano: al
/// despertar hay que crear otra.
pub struct StayAwake(OwnedHandle);

impl StayAwake {
    pub fn begin() -> io::Result<Self> {
        let mut reason: Vec<u16> = why().encode_utf16().chain([0]).collect();
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(reason.as_mut_ptr()) },
        };
        unsafe {
            let request = own(PowerCreateRequest(&context).map_err(os_error)?);
            PowerSetRequest(raw(&request), PowerRequestSystemRequired).map_err(os_error)?;
            Ok(Self(request))
        }
    }
}

impl Drop for StayAwake {
    fn drop(&mut self) {
        let _ = unsafe { PowerClearRequest(raw(&self.0), PowerRequestSystemRequired) };
    }
}

/// Si el PC está enchufado. Uno que no lo sabe es que no tiene batería.
pub fn on_mains() -> bool {
    const ON_BATTERY: u8 = 0;
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) }.is_err() || status.ACLineStatus != ON_BATTERY
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dura un instante: solo comprueba que Windows la acepta, y que se puede tener otra antes de soltarla.
    #[test]
    fn windows_acepta_la_peticion() {
        let first = StayAwake::begin().unwrap();
        let second = StayAwake::begin().unwrap();
        drop(first);
        drop(second);
        println!("enchufado: {}", on_mains());
    }
}
