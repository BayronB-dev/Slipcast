//! Quién puede escribir en las carpetas de Slipcast.
//!
//! El servicio corre como SYSTEM: quien pueda cambiar sus archivos manda en todo el equipo.

use super::{files, Plain};
use mirror_proto::language::both;
use std::fs;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::core::{Owned, HSTRING, PWSTR};
use windows::Win32::Foundation::{HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SetSecurityInfo, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    GetSecurityDescriptorDacl, IsWellKnownSid, WinBuiltinAdministratorsSid, WinLocalSystemSid, ACL,
    DACL_SECURITY_INFORMATION, OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    UNPROTECTED_DACL_SECURITY_INFORMATION,
};
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
    WRITE_DAC,
};

/// Dueño y permisos de una carpeta, en el lenguaje de Windows (SDDL).
#[derive(Clone, Copy)]
pub struct Rights {
    pub owner: &'static str,
    /// La `P` impide heredar los de la carpeta de arriba, donde en ProgramData escribe cualquiera.
    pub access: &'static str,
    /// A quién se le puede confiar una carpeta que ya existía.
    pub trusted: fn(PSID) -> bool,
}

/// SYSTEM y administradores, control total; el resto lee y ejecuta.
pub const PROGRAM: Rights = Rights {
    owner: "O:BAG:BA",
    access: "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)",
    trusted: is_admin,
};
/// SYSTEM y administradores, y nadie más ni para leer: aquí están las claves.
pub const DATA: Rights =
    Rights { owner: "O:BAG:BA", access: "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", trusted: is_admin };

fn is_admin(owner: PSID) -> bool {
    unsafe {
        [WinLocalSystemSid, WinBuiltinAdministratorsSid]
            .into_iter()
            .any(|sid| IsWellKnownSid(owner, sid).as_bool())
    }
}

struct Descriptor(Owned<HLOCAL>);

impl Descriptor {
    fn parse(text: &str) -> io::Result<Self> {
        let mut raw = PSECURITY_DESCRIPTOR::default();
        unsafe {
            let text = HSTRING::from(text);
            ConvertStringSecurityDescriptorToSecurityDescriptorW(&text, SDDL_REVISION_1, &mut raw, None)
                .plain()?;
            Ok(Self(Owned::new(HLOCAL(raw.0))))
        }
    }

    fn raw(&self) -> PSECURITY_DESCRIPTOR {
        PSECURITY_DESCRIPTOR(self.0 .0)
    }

    /// Los permisos en texto, siempre escritos de la misma forma.
    fn access(&self) -> io::Result<String> {
        unsafe {
            let (what, mut text) = (DACL_SECURITY_INFORMATION, PWSTR::null());
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                self.raw(),
                SDDL_REVISION_1,
                what,
                &mut text,
                None,
            )
            .plain()?;
            let _text = Owned::new(HLOCAL(text.0 as _));
            text.to_string().map_err(io::Error::other)
        }
    }
}

/// Crea la carpeta ya cerrada: no hay un instante en que otro pueda colarse.
pub fn create_dir(dir: &Path, rights: &Rights) -> io::Result<()> {
    let descriptor = Descriptor::parse(&[rights.owner, rights.access].concat())?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.raw().0,
        bInheritHandle: false.into(),
    };
    unsafe { CreateDirectoryW(&HSTRING::from(dir), Some(&attributes)) }.plain()
}

/// Deja la carpeta cerrada, exista o no. Si la había creado otra cuenta, la aparta sin borrarla:
/// quien la controla podría desviar el borrado hacia otro sitio.
pub fn secure_dir(dir: &Path, rights: &Rights) -> io::Result<()> {
    let already = |error: &io::Error| error.kind() == io::ErrorKind::AlreadyExists;
    for n in 1..100 {
        match create_dir(dir, rights) {
            Err(error) if already(&error) => {}
            other => return other,
        }
        if adopt(dir, rights)? {
            return Ok(());
        }
        match files::rename(dir, &dir.with_extension(format!("ajena-{n}"))) {
            Err(error) if !already(&error) => return Err(error),
            _ => {}
        }
    }
    Err(io::Error::other(both(
        "otra cuenta vuelve a crear la carpeta una y otra vez",
        "another account keeps creating the folder again",
    )))
}

/// Cierra una carpeta que ya existía. Devuelve `false` si no es de fiar.
fn adopt(dir: &Path, rights: &Rights) -> io::Result<bool> {
    // Sin compartir el borrado, nadie puede cambiarla por otra mientras tanto.
    let opened = fs::OpenOptions::new()
        .access_mode(READ_CONTROL.0 | WRITE_DAC.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(dir);
    let folder = match opened {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Ok(false),
        other => other?,
    };
    let kind =
        folder.metadata()?.file_attributes() & (FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0);
    let (owner_is_trusted, access) = security(&folder, rights)?;
    if kind != FILE_ATTRIBUTE_DIRECTORY.0 || !owner_is_trusted {
        return Ok(false);
    }
    if !is_closed(&access, &Descriptor::parse(rights.access)?.access()?) {
        set_access(&folder, rights.access, PROTECTED_DACL_SECURITY_INFORMATION)?;
        evict(dir, rights)?;
    }
    Ok(true)
}

/// Si el dueño es de fiar, y los permisos en texto.
fn security(file: &fs::File, rights: &Rights) -> io::Result<(bool, String)> {
    unsafe {
        let (mut owner, mut raw) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
        let wanted = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let handle = HANDLE(file.as_raw_handle());
        GetSecurityInfo(handle, SE_FILE_OBJECT, wanted, Some(&mut owner), None, None, None, Some(&mut raw))
            .ok()
            .plain()?;
        let descriptor = Descriptor(Owned::new(HLOCAL(raw.0)));
        Ok(((rights.trusted)(owner), descriptor.access()?))
    }
}

/// Compara permisos sin tener en cuenta las marcas que Windows añade por su cuenta.
fn is_closed(access: &str, expected: &str) -> bool {
    let entries = |text: &str| text.find('(').map(|at| text[at..].to_owned());
    access.starts_with("D:P") && entries(access) == entries(expected)
}

/// Cambia los permisos propios de un archivo o una carpeta, y si hereda además los de la carpeta de arriba.
fn set_access(file: &fs::File, access: &str, inherit: OBJECT_SECURITY_INFORMATION) -> io::Result<()> {
    let descriptor = Descriptor::parse(access)?;
    unsafe {
        let (mut present, mut defaulted) = Default::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        GetSecurityDescriptorDacl(descriptor.raw(), &mut present, &mut dacl, &mut defaulted).plain()?;
        let what = DACL_SECURITY_INFORMATION | inherit;
        let handle = HANDLE(file.as_raw_handle());
        SetSecurityInfo(handle, SE_FILE_OBJECT, what, None, None, Some(dacl), None).ok().plain()
    }
}

/// Si la carpeta es de quien se puede confiar. Una que creó otra cuenta puede ser un enlace a cualquier sitio, y lo que
/// se escribiera o borrara en ella acabaría allí.
pub fn is_trusted(dir: &Path, rights: &Rights) -> io::Result<bool> {
    Ok(security(&open_itself(dir, READ_CONTROL.0)?, rights)?.0)
}

/// Abre un archivo o una carpeta y, si es un enlace, el propio enlace y no a dónde lleva.
fn open_itself(path: &Path, access: u32) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
}

/// Saca lo que otra cuenta dejara dentro mientras la carpeta estuvo abierta: podría ser un
/// dispositivo emparejado que nadie emparejó. Lo demás se queda, pero sin más permisos que los de la carpeta.
fn evict(dir: &Path, rights: &Rights) -> io::Result<()> {
    for entry in dir.read_dir()? {
        let path = entry?.path();
        let file = open_itself(&path, READ_CONTROL.0)?;
        let kind = file.metadata()?.file_attributes();
        let is_dir = kind & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
        let keep = kind & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 && security(&file, rights)?.0;
        if keep {
            set_access(
                &open_itself(&path, READ_CONTROL.0 | WRITE_DAC.0)?,
                "D:",
                UNPROTECTED_DACL_SECURITY_INFORMATION,
            )?;
        }
        drop(file);
        match (keep, is_dir) {
            (true, true) => evict(&path, rights)?,
            (true, false) => {}
            (false, true) => fs::remove_dir_all(&path)?,
            (false, false) => fs::remove_file(&path)?,
        }
    }
    Ok(())
}
