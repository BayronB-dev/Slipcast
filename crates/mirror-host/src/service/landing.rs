//! Dónde quedan los archivos que envían los celulares: en Descargas, carpeta Slipcast, de quien esté delante del PC.
//!
//! El servicio corre como SYSTEM y podría escribir en cualquier sitio, también a través de un enlace que alguien pusiera
//! en esa carpeta. Por eso el destino se abre con la identidad de la persona, y a partir de ahí solo se usa lo ya
//! abierto: ni para escribir ni para borrar se vuelve a buscar por su nombre.

use super::arrivals::Place;
use super::launch::{active_session, person_of, session_of, user_and_lock};
use crate::win::{os_error, raw, with_identity};
use mirror_core::files::{why_unwritten, Target};
use mirror_proto::session::Declined;
use std::fs::{create_dir_all, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::core::HSTRING;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::ImpersonateLoggedOnUser;
use windows::Win32::Storage::FileSystem::{
    FileDispositionInfo, GetDiskFreeSpaceExW, SetFileInformationByHandle, DELETE, FILE_DISPOSITION_INFO,
    FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_CREATE};

/// Dentro de Descargas.
const FOLDER: &str = "Slipcast";
/// Lo que tiene que quedar libre además de lo que ocupe el archivo: un disco lleno estropea Windows entero.
const SPARE: u64 = 200_000_000;
/// Los nombres ocupados por algo que está llegando ahora mismo que se saltan antes de pensar que lo que pasa es que en
/// esa carpeta no se puede escribir: Windows contesta lo mismo.
const MAX_DENIED: u32 = 100;
/// Lo que apunta también un navegador en lo que descarga, en un anexo del archivo que no se ve. Con eso, Windows avisa antes
/// de abrir un programa desconocido y Office no ejecuta las macros: lo que se comparte puede venir de cualquier chat.
const FROM_OUTSIDE: (&str, &str) = (":Zone.Identifier", "[ZoneTransfer]\r\nZoneId=3\r\n");

#[derive(Clone)]
pub enum Landing {
    /// En las Descargas de la persona que está delante de este PC.
    Person,
    /// En esta carpeta y con la identidad de este proceso. Para desarrollo y pruebas.
    In(PathBuf),
    /// Donde decida una prueba, por el nombre y el tamaño.
    Someone(Arc<Decide>),
}

/// Dónde quedó y con qué escribirlo. Si no se pudo, en qué sesión de Windows se intentó, si había alguien, y por qué.
pub type Opened = Result<(Place, Target), (Option<u32>, Declined)>;
pub type Decide = dyn Fn(&str, u64) -> Opened + Send + Sync;

impl Landing {
    /// Abre un archivo nuevo, y nunca encima de otro. Puede tardar medio minuto: Descargas puede estar en una unidad de
    /// red apagada. `name` ya tiene que haber pasado por [`mirror_core::files::safe_name`].
    pub fn open(&self, name: &str, size: u64) -> Opened {
        let (session, created) = match self {
            Self::Someone(decide) => return decide(name, size),
            Self::In(folder) => {
                (session_of(std::process::id()).unwrap_or_default(), create(folder, name, size))
            }
            Self::Person => {
                // Con la sesión bloqueada se recibe igual: sus carpetas siguen ahí.
                let session = active_session().filter(|session| user_and_lock(*session).0);
                let session = session.ok_or((None, Declined::NobodyThere))?;
                let created = person_of(session).and_then(|person| {
                    as_person(&person, || create(&downloads(&person)?.join(FOLDER), name, size))
                });
                (session, created)
            }
        };
        match created {
            Ok((path, file)) => Ok((Place { session, path }, Box::new(file))),
            Err(error) => {
                // Sin el nombre ni la carpeta: son de la persona.
                log::warn!("no se puede guardar lo que envía un celular: {error}");
                Err((Some(session), why_unwritten(&error)))
            }
        }
    }
}

/// Hace algo con la identidad de esa persona. Afecta solo al hilo actual.
fn as_person<T>(person: &OwnedHandle, action: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    with_identity(|| unsafe { ImpersonateLoggedOnUser(raw(person)) }, action)?
}

/// Donde esa persona tenga puesta Descargas, que puede no ser la carpeta de siempre.
fn downloads(person: &OwnedHandle) -> io::Result<PathBuf> {
    let path = unsafe {
        let path =
            SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_CREATE, Some(raw(person))).map_err(os_error)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        text.map_err(io::Error::other)?
    };
    Ok(path.into())
}

fn create(folder: &Path, name: &str, size: u64) -> io::Result<(PathBuf, Unfinished)> {
    create_dir_all(folder)?;
    // Si no se sabe cuánto queda se intenta igual: si no cabe, lo dirá el disco.
    if free_space(folder).is_ok_and(|free| free < size.saturating_add(SPARE)) {
        return Err(ErrorKind::StorageFull.into());
    }
    let (mut copy, mut denied) = (1, 0);
    loop {
        let path = folder.join(numbered(name, copy));
        let opened = OpenOptions::new()
            .write(true)
            .create_new(true)
            // Para poder borrarlo desde lo abierto.
            .access_mode((FILE_GENERIC_WRITE | DELETE).0)
            .share_mode(FILE_SHARE_READ.0)
            .open(&path);
        match opened {
            Ok(file) => {
                // Antes de marcarlo para borrarse: después, Windows ya no deja abrir nada suyo.
                if let Err(error) = mark_from_outside(&path) {
                    // En una memoria USB, por ejemplo, no hay dónde apuntarlo.
                    log::info!("Windows no sabrá que este archivo vino de fuera: {error}");
                }
                return Unfinished::new(file).map(|file| (path, file));
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) if error.kind() == ErrorKind::PermissionDenied && denied < MAX_DENIED => denied += 1,
            Err(error) => return Err(error),
        }
        copy += 1;
    }
}

fn mark_from_outside(path: &Path) -> io::Result<()> {
    let (stream, content) = FROM_OUTSIDE;
    let mut place = path.as_os_str().to_owned();
    place.push(stream);
    // El archivo sigue abierto, y con permiso para borrarlo: hay que admitirlo.
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let mut file =
        OpenOptions::new().write(true).create(true).truncate(true).share_mode(share.0).open(place)?;
    file.write_all(content.as_bytes())
}

/// Como lo hace el Explorador: «foto (2).jpg».
fn numbered(name: &str, copy: u32) -> String {
    if copy == 1 {
        return name.into();
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => format!("{stem} ({copy}).{extension}"),
        _ => format!("{name} ({copy})"),
    }
}

/// Lo que esa persona puede ocupar todavía en el disco de la carpeta.
fn free_space(folder: &Path) -> io::Result<u64> {
    let mut free = 0;
    // En una carpeta de red, Windows exige la barra del final.
    let folder = HSTRING::from(folder.join("").as_path());
    unsafe { GetDiskFreeSpaceExW(&folder, Some(&mut free), None, None) }.map_err(os_error)?;
    Ok(free)
}

/// Un archivo que todavía no está entero. Mientras tanto está marcado para borrarse: Windows lo borra solo cuando nadie
/// lo tiene abierto, también si el servicio se cae a la mitad.
struct Unfinished(File);

impl Unfinished {
    fn new(file: File) -> io::Result<Self> {
        mark(&file, true)?;
        Ok(Self(file))
    }
}

impl Write for Unfinished {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }

    /// Ya está entero: se queda. Ver [`Target`].
    fn flush(&mut self) -> io::Result<()> {
        mark(&self.0, false)
    }
}

/// Que Windows lo borre al cerrarse, o que ya no.
fn mark(file: &File, delete: bool) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: delete };
    let (handle, size) = (HANDLE(file.as_raw_handle()), size_of_val(&info) as u32);
    unsafe { SetFileInformationByHandle(handle, FileDispositionInfo, (&raw const info).cast(), size) }
        .map_err(os_error)
}

#[cfg(test)]
mod tests {
    use super::super::files::tests::identity::{self, Identity};
    use super::super::store::tests::Folder;
    use super::*;
    use mirror_core::files::safe_name;

    /// Lo que hay en la carpeta, en orden.
    fn inside(folder: &Folder) -> Vec<String> {
        let files = std::fs::read_dir(&folder.0).unwrap();
        let mut names: Vec<_> = files.map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    fn open(folder: &Folder, name: &str) -> (PathBuf, Target) {
        let (place, file) = Landing::In(folder.0.clone()).open(name, 10).unwrap();
        assert_eq!(place.session, session_of(std::process::id()).unwrap());
        (place.path, file)
    }

    #[test]
    fn lo_entero_se_queda_y_lo_incompleto_no() {
        let folder = Folder::new();
        let (path, mut whole) = open(&folder, "foto año.jpg");
        whole.write_all(b"entera").unwrap();
        whole.flush().unwrap();
        drop(whole);
        assert_eq!(std::fs::read(&path).unwrap(), b"entera");
        assert_eq!(path, folder.0.join("foto año.jpg"));

        let (path, mut half) = open(&folder, "video.mp4");
        half.write_all(b"la mit").unwrap();
        assert!(File::open(&path).is_err(), "a medias no lo abre nadie");
        drop(half);
        assert_eq!(inside(&folder), ["foto año.jpg"]);
    }

    /// Sin la marca, un programa o un documento con macros se abriría sin los avisos que daría descargado en este PC.
    #[test]
    fn windows_sabe_que_vino_de_fuera() {
        let folder = Folder::new();
        let origin = |path: &Path| std::fs::read_to_string(format!("{}:Zone.Identifier", path.display()));
        let (path, mut whole) = open(&folder, "factura.docm");
        whole.write_all(b"entera").unwrap();
        whole.flush().unwrap();
        drop(whole);
        assert_eq!(origin(&path).unwrap(), "[ZoneTransfer]\r\nZoneId=3\r\n");
        assert_eq!(std::fs::read(&path).unwrap(), b"entera");

        let (path, mut half) = open(&folder, "programa.exe");
        half.write_all(b"MZ").unwrap();
        drop(half);
        assert!(origin(&path).is_err());
        assert_eq!(inside(&folder), ["factura.docm"], "tampoco queda la marca de lo que no llegó");
    }

    #[test]
    fn nunca_se_escribe_encima_de_otro() {
        let folder = Folder::new();
        std::fs::create_dir_all(folder.0.join("a.tar.gz")).unwrap();
        std::fs::write(folder.0.join("leeme"), "el de antes").unwrap();
        // El primero todavía está llegando.
        let mut coming: Vec<_> = (0..3).map(|_| open(&folder, "leeme")).collect();
        coming.push(open(&folder, "a.tar.gz"));
        for (_, file) in &mut coming {
            file.flush().unwrap();
        }
        drop(coming);
        let expected = ["a.tar (2).gz", "a.tar.gz", "leeme", "leeme (2)", "leeme (3)", "leeme (4)"];
        assert_eq!(inside(&folder), expected);
        assert_eq!(std::fs::read(folder.0.join("leeme")).unwrap(), b"el de antes");
    }

    #[test]
    fn si_no_cabe_se_dice_antes_de_empezar() {
        let folder = Folder::new();
        let landing = Landing::In(folder.0.clone());
        for size in [u64::MAX, u64::MAX - SPARE, 1 << 60] {
            let (session, why) = landing.open("a", size).map(drop).unwrap_err();
            assert_eq!((session, why), (session_of(std::process::id()).ok(), Declined::NoSpace), "{size}");
        }
        assert!(inside(&folder).is_empty());
        let free = free_space(&folder.0).unwrap();
        assert!(free > 0 && free < 1 << 60);
    }

    /// Los que en Windows no son archivos ya llegan con otro nombre, y los larguísimos, recortados.
    #[test]
    fn cualquier_nombre_que_mande_el_celular_vale() {
        let folder = Folder::new();
        for name in ["CON", "nul.txt", "../../fuera.txt", "a:b|c?.txt", "...", &"ñ".repeat(4_000)] {
            let name = safe_name(name);
            let (path, mut file) = open(&folder, &name);
            file.write_all(b"x").unwrap();
            file.flush().unwrap();
            drop(file);
            assert_eq!(path, folder.0.join(&name));
            assert_eq!(std::fs::read(&path).unwrap(), b"x", "{name}");
        }
        assert_eq!(inside(&folder).len(), 6);
        assert!(!folder.0.with_file_name("fuera.txt").exists());
    }

    /// El servicio corre como SYSTEM: si abriera él, un enlace en Descargas bastaría para escribir donde la persona no
    /// puede.
    #[test]
    fn no_se_escribe_donde_la_persona_no_puede() {
        let folder = Folder::new();
        std::fs::create_dir_all(&folder.0).unwrap();
        let barred = folder.0.join("de otro");
        identity::folder_only_for_me(&barred);
        let person = Identity::Restricted.token();
        let tried = as_person(&person, || create(&barred, "x.txt", 1).map(drop));
        assert_eq!(why_unwritten(&tried.unwrap_err()), Declined::CannotWrite);
        // El hilo recupera su identidad, que sí puede.
        create(&barred, "x.txt", 1).unwrap();
    }

    /// Después de abrirlo el hilo vuelve a ser el servicio, y quien escribe es otro.
    #[test]
    fn lo_que_se_abre_como_la_persona_se_escribe_y_se_cierra_sin_serlo() {
        let folder = Folder::new();
        let person = Identity::Own.token();
        let open = || as_person(&person, || create(&folder.0, "x.txt", 1)).unwrap();
        let (path, mut whole) = open();
        let (_, mut half) = open();
        std::thread::spawn(move || {
            half.write_all(b"me").unwrap();
            whole.write_all(b"entero").unwrap();
            whole.flush().unwrap();
        })
        .join()
        .unwrap();
        assert_eq!(
            (inside(&folder), std::fs::read(path).unwrap()),
            (vec!["x.txt".to_owned()], b"entero".into())
        );
    }

    /// Solo se pregunta cuál es: ninguna prueba escribe ahí.
    #[test]
    fn se_sabe_donde_tiene_descargas_la_persona() {
        let folder = downloads(&Identity::Own.token()).unwrap();
        assert!(folder.is_absolute(), "{folder:?}");
    }
}
