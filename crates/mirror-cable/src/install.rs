//! Instalar o actualizar la app, y explicar por qué el celular no quiso.

use crate::adb::Output;
use crate::handset::{brief, clean, shell_line, Handset};
use crate::{CableError, Cancel, Order, Phone, PACKAGE};
use std::time::Duration;

/// Con margen para que la persona conteste a lo que pregunte el celular.
const LIMIT: Duration = Duration::from_secs(5 * 60);
/// A partir de aquí es probable que el celular esté esperando una respuesta.
const PATIENCE: Duration = Duration::from_secs(15);

/// Compilarla entera lleva unos 3 s en un celular de gama media.
const COMPILE: Duration = Duration::from_secs(20);

/// Recién instalada, Android la ejecuta sin compilar hasta que la optimiza por su cuenta, de noche y cargando:
/// mientras tanto abre más despacio. Si este celular no sabe hacerlo ahora o tarda demasiado, se queda así.
pub(crate) fn compile(phone: &Handset) -> Result<(), CableError> {
    let words = ["cmd", "package", "compile", "-m", "speed", "-f", PACKAGE];
    match phone.shell_within(&words, COMPILE, false) {
        Err(CableError::Timeout) => Ok(()),
        other => other.map(drop),
    }
}

/// `about`: cómo es ese celular. `waiting` se llama si la instalación se alarga.
pub(crate) fn install(
    phone: &Handset,
    order: &Order,
    about: &Phone,
    mut waiting: impl FnMut(),
) -> Result<(), CableError> {
    if !order.apk.is_file() {
        return Err(CableError::ApkDamaged);
    }
    // `--no-streaming` por dos motivos. Por defecto adb instala de forma incremental y sigue enviando
    // el APK después de decir «Success»: quitar el cable enseguida dejaría la app a medias. Y sin
    // copiarlo antes al celular, adb no cuenta por qué se negó si se niega pronto, como sin espacio.
    // Y sin decir para quién, la instala también en los demás perfiles: en un Samsung aparecería otro Slipcast,
    // sin unir, en la Carpeta segura.
    let args = ["install", "--no-streaming", "-r", "-g", "--user", "current"].map(AsRef::as_ref);
    let args = [&args, [order.apk.as_os_str()].as_slice()].concat();
    let mut removed = false;
    loop {
        let output = phone.run(&args, LIMIT, PATIENCE, &mut waiting).inspect_err(|why| {
            if matches!(why, CableError::Cancelled | CableError::Timeout) {
                remove_copy(phone, order);
            }
        })?;
        match read(&output, about) {
            Err(CableError::SignatureMismatch) if removed => return Err(CableError::UninstallFailed),
            Err(CableError::SignatureMismatch) if order.replace => {
                // Lo que conteste da igual: lo dirá la próxima instalación.
                phone.run(&["uninstall".as_ref(), PACKAGE.as_ref()], LIMIT, LIMIT, || {})?;
                removed = true;
            }
            result => return result,
        }
    }
}

/// adb copia el APK al celular y solo lo borra si llega al final. Un intento y sin insistir: la
/// persona está esperando, y la próxima instalación usa el mismo archivo.
fn remove_copy(phone: &Handset, order: &Order) {
    let Some(name) = order.apk.file_name() else { return };
    let line = shell_line(&["rm", "-f", &format!("/data/local/tmp/{}", name.to_string_lossy())]);
    let args = ["-s", phone.serial, "shell", &line].map(AsRef::as_ref);
    let _ = phone.adb.run(&args, Duration::from_secs(3), Cancel::NEVER);
}

/// Qué pasó, según lo que dijeron adb y el instalador de Android.
fn read(output: &Output, about: &Phone) -> Result<(), CableError> {
    if output.out.lines().any(|line| line.trim() == "Success") {
        return Ok(());
    }
    let text = [output.out.as_str(), output.err.as_str()].join("\n");
    let has = |marks: &[&str]| marks.iter().any(|mark| text.contains(mark));
    if has(&["INSTALL_FAILED_VERSION_DOWNGRADE"]) {
        // El celular tiene una versión más nueva: sirve igual y no hay nada que instalar.
        return Ok(());
    }
    log::warn!("no se instaló ({}): {} {}", output.code, brief(&output.err), brief(&output.out));
    Err(if has(&["INSTALL_FAILED_UPDATE_INCOMPATIBLE"]) {
        CableError::SignatureMismatch
    } else if has(&[
        "INSTALL_FAILED_INSUFFICIENT_STORAGE",
        "ot enough space",
        "No space left",
        "no room on allowed volumes",
        "No suitable internal storage",
    ]) {
        CableError::NoSpace
    } else if has(&[
        "INSTALL_FAILED_USER_RESTRICTED",
        "INSTALL_FAILED_VERIFICATION_",
        "INSTALL_FAILED_ABORTED",
        "User restriction prevents installing",
    ]) {
        CableError::InstallBlocked(about.brand)
    } else if has(&["INSTALL_FAILED_OLDER_SDK"]) {
        CableError::AndroidTooOld(about.android.clone())
    } else if has(&["INSTALL_FAILED_NO_MATCHING_ABIS"]) {
        CableError::Not64Bits
    } else if has(&["INSTALL_PARSE_FAILED_", "INSTALL_FAILED_INVALID_APK"]) {
        CableError::ApkDamaged
    } else if output.cut() {
        CableError::Disconnected
    } else {
        let code = text.split_once("Failure [").map_or("", |(_, rest)| rest);
        let code = code.split(|c: char| !c.is_ascii_uppercase() && c != '_').next().unwrap_or_default();
        CableError::InstallFailed(if code.is_empty() { "sin motivo".into() } else { clean(code, 60) })
    })
}
