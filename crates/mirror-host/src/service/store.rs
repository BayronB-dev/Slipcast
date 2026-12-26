//! Lo que hay que recordar entre arranques: identidad, dispositivos y ajustes.
//!
//! Va cifrado con la clave de este equipo (DPAPI de máquina): una copia del archivo no
//! sirve en otro. Dentro del equipo lo protegen los permisos de su carpeta.
//!
//! Nunca se borra nada. Hay siempre dos copias iguales, y un archivo que no se entiende
//! se aparta con otro nombre antes de seguir con la otra.

use crate::win::{os_error, SecurityDescriptor, SYSTEM_SID};
use mirror_core::clock::unix_ms;
use mirror_core::identity::Identity;
use mirror_core::{IdentitySeed, PeerRecord};
use mirror_proto::ipc::Settings;
use mirror_proto::DeviceId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN,
    CRYPT_INTEGER_BLOB,
};
use windows::Win32::Storage::FileSystem::CreateDirectoryW;

const FILE: &str = "slipcast.dat";
const BACKUP: &str = "slipcast.copia.dat";
const DRAFT: &str = "slipcast.nuevo.dat";
/// Lo que había justo antes de cambiar de versión, escrito por la que se va. Si hay que volver a ella y no
/// entiende lo que guardó la nueva, sin esto empezaría de cero. Lo borra el instalador al acabar la prueba.
const KEPT: &str = "slipcast.antes.dat";
const KEPT_DRAFT: &str = "slipcast.antes.nuevo.dat";

#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    seed: [u8; 32],
    #[serde(default)]
    pub peers: Vec<PeerRecord>,
    /// Nombres que puso el usuario. Aparte, porque el propio dispositivo cambia el suyo.
    #[serde(default)]
    pub names: BTreeMap<DeviceId, String>,
    #[serde(default)]
    pub settings: Settings,
}

impl Saved {
    fn new() -> Self {
        let seed = Identity::generate_seed().0;
        Self { seed, peers: Vec::new(), names: BTreeMap::new(), settings: Settings::default() }
    }

    pub fn seed(&self) -> IdentitySeed {
        IdentitySeed(self.seed)
    }
}

pub struct Store {
    folder: PathBuf,
}

impl Store {
    /// Con `closed`, si la carpeta no existe nace accesible solo para SYSTEM y los
    /// administradores.
    pub fn open(folder: &Path, closed: bool) -> io::Result<Self> {
        if closed && !folder.exists() {
            if let Some(parent) = folder.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let sddl = format!("D:P(A;OICI;FA;;;{SYSTEM_SID})(A;OICI;FA;;;BA)");
            let security = SecurityDescriptor::from_sddl(&sddl)?;
            unsafe { CreateDirectoryW(&HSTRING::from(folder), Some(&security.attributes())) }
                .map_err(os_error)?;
        } else {
            std::fs::create_dir_all(folder)?;
        }
        Ok(Self { folder: folder.into() })
    }

    /// Lo guardado, o una identidad nueva si nunca hubo nada. Solo falla si el disco no
    /// deja leer: crear entonces otra identidad perdería los emparejamientos.
    pub fn load(&self) -> io::Result<Saved> {
        if let Some(saved) = read(&self.folder.join(FILE))? {
            return Ok(saved);
        }
        for (name, what) in [(BACKUP, "la copia"), (KEPT, "antes de cambiar de versión")] {
            if let Some(saved) = read(&self.folder.join(name))? {
                log::warn!("se recuperaron los datos de {what}");
                self.save(&saved)?;
                return Ok(saved);
            }
        }
        let saved = Saved::new();
        self.save(&saved)?;
        Ok(saved)
    }

    /// Guarda aparte lo que hay ahora, justo antes de que otra versión ocupe el sitio de esta.
    pub fn keep_for_return(folder: &Path) -> io::Result<()> {
        let bytes = std::fs::read(folder.join(FILE))?;
        // Una copia de algo dañado no serviría de nada, y para saberlo hay que mirarla ahora.
        open(&bytes)?;
        write(folder, KEPT_DRAFT, KEPT, &bytes)
    }

    /// Lo guardado, si lo hay, sin tocar nada: ni crea una identidad ni aparta lo dañado.
    pub fn peek(folder: &Path) -> io::Result<Option<Saved>> {
        let mut result = Ok(None);
        for name in [FILE, BACKUP] {
            match std::fs::read(folder.join(name)).and_then(|bytes| open(&bytes)) {
                Ok(saved) => return Ok(Some(saved)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => result = Err(error),
            }
        }
        result
    }

    /// O queda todo lo nuevo o queda todo lo anterior, aunque se corte la luz.
    pub fn save(&self, saved: &Saved) -> io::Result<()> {
        let bytes = protect(&serde_json::to_vec(saved)?)?;
        // Primero uno y después el otro: en todo momento hay al menos uno entero. La copia
        // no puede ser la versión anterior: le faltaría el último celular emparejado, que
        // suele ser el único.
        [FILE, BACKUP].into_iter().try_for_each(|name| write(&self.folder, DRAFT, name, &bytes))
    }
}

fn write(folder: &Path, draft: &str, name: &str, bytes: &[u8]) -> io::Result<()> {
    let draft = folder.join(draft);
    let mut output = File::create(&draft)?;
    output.write_all(bytes)?;
    output.sync_all()?;
    drop(output);
    std::fs::rename(&draft, folder.join(name))
}

/// `None` si no existe o si está dañado; en ese caso lo aparta con otro nombre.
fn read(path: &Path) -> io::Result<Option<Saved>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    match open(&bytes) {
        Ok(saved) => Ok(Some(saved)),
        Err(error) => {
            let aside = path.with_extension(format!("danado-{}.dat", unix_ms()));
            log::error!("{} está dañado y se aparta como {}: {error}", path.display(), aside.display());
            std::fs::rename(path, aside)?;
            Ok(None)
        }
    }
}

fn open(sealed: &[u8]) -> io::Result<Saved> {
    Ok(serde_json::from_slice(&unprotect(sealed)?)?)
}

fn protect(plain: &[u8]) -> io::Result<Vec<u8>> {
    transform(plain, |input, output| unsafe {
        let flags = CRYPTPROTECT_LOCAL_MACHINE | CRYPTPROTECT_UI_FORBIDDEN;
        CryptProtectData(input, PCWSTR::null(), None, None, None, flags, output)
    })
}

fn unprotect(sealed: &[u8]) -> io::Result<Vec<u8>> {
    transform(sealed, |input, output| unsafe {
        CryptUnprotectData(input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, output)
    })
}

fn transform(
    data: &[u8],
    call: impl FnOnce(*const CRYPT_INTEGER_BLOB, *mut CRYPT_INTEGER_BLOB) -> windows::core::Result<()>,
) -> io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    call(&input, &mut output).map_err(os_error)?;
    unsafe {
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(result)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mirror_proto::ipc::CloudChoice;
    use mirror_proto::DeviceKind;
    use serde_json::Value;
    use windows::Win32::Security::{SetFileSecurityW, DACL_SECURITY_INFORMATION};

    /// Carpeta propia que se borra al terminar.
    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new() -> Self {
            let mut random = [0u8; 8];
            getrandom::fill(&mut random).unwrap();
            let name = format!("mirror-prueba-{:016x}", u64::from_ne_bytes(random));
            Self(std::env::temp_dir().join(name))
        }
        fn files(&self) -> Vec<String> {
            let entries = std::fs::read_dir(&self.0).unwrap();
            let mut names: Vec<String> =
                entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
        fn damaged(&self) -> usize {
            self.files().iter().filter(|name| name.contains("danado")).count()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn peer(n: u8) -> PeerRecord {
        PeerRecord {
            id: DeviceId::from_public_key(&[n; 32]),
            kind: DeviceKind::Phone,
            name: format!("Celular {n}"),
            public_key: [n; 32],
            pair_key: [n ^ 0x55; 32],
            paired_at_ms: 1,
            known_addrs: vec!["192.168.1.20:47821".parse().unwrap()],
            macs: Vec::new(),
            cloud_url: None,
            cloud_pass: None,
            via: None,
        }
    }

    #[test]
    fn almacen_cifrado_ida_y_vuelta() {
        let folder = Folder::new();
        let store = Store::open(&folder.0, false).unwrap();
        let mut saved = store.load().unwrap();
        assert!(saved.peers.is_empty());
        saved.peers.push(peer(1));
        saved.names.insert(peer(1).id, "El de Ana".into());
        saved.settings.max_fps = 90;
        store.save(&saved).unwrap();

        let again = Store::open(&folder.0, false).unwrap().load().unwrap();
        assert_eq!(again.seed, saved.seed, "la identidad no cambia de un arranque a otro");
        assert_eq!((again.peers[0].id, again.peers[0].pair_key), (peer(1).id, peer(1).pair_key));
        assert_eq!((again.names, again.settings), (saved.names, saved.settings));

        let raw = std::fs::read(folder.0.join(FILE)).unwrap();
        let contains = |secret: &[u8]| raw.windows(secret.len()).any(|window| window == secret);
        assert!(!contains(b"Celular") && !contains(&saved.seed) && !contains(b"peers"));
    }

    /// Si todo lo que había en `old` sigue igual en `new`, que puede llevar más cosas.
    fn keeps(new: &Value, old: &Value) -> bool {
        match (new, old) {
            (Value::Object(new), Value::Object(old)) => {
                old.iter().all(|(name, value)| new.get(name).is_some_and(|now| keeps(now, value)))
            }
            (Value::Array(new), Value::Array(old)) => {
                new.len() == old.len() && new.iter().zip(old).all(|(new, old)| keeps(new, old))
            }
            _ => new == old,
        }
    }

    /// Lo que guardó la 0.4.0. Quien actualiza no pierde a nadie ni elige nada otra vez; y si vuelve atrás, ella
    /// ignora lo que no conoce, pero lo suyo tiene que estar como lo dejó.
    #[test]
    fn los_datos_de_la_0_4_0_valen_en_los_dos_sentidos() {
        let old = serde_json::json!({
            "seed": vec![7u8; 32],
            "peers": [{
                "id": peer(1).id,
                "kind": "phone",
                "name": "moto g(60)",
                "public_key": vec![1u8; 32],
                "pair_key": vec![2u8; 32],
                "paired_at_ms": 5,
                "known_addrs": ["192.168.1.20:47821"],
                "macs": [],
                "cloud_url": null,
                "via": null,
            }],
            "names": { peer(1).id.to_string(): "El de Ana" },
            "settings": {
                "lan_only": true,
                "cloud_url": "https://el-mio.workers.dev",
                "allow_control": false,
                "share_audio": false,
                "share_clipboard": false,
                "max_fps": 60,
                "lock_after_session": true,
                "allow_power": false,
                "cloud": "own",
                "notify_updates": false,
                "keep_available": true,
                "sleep_told": true,
            },
        });
        let saved: Saved = serde_json::from_value(old.clone()).unwrap();
        assert_eq!((saved.seed, saved.peers[0].pair_key), ([7; 32], [2; 32]));
        let expected = Settings {
            lan_only: true,
            cloud_url: Some("https://el-mio.workers.dev".into()),
            allow_control: false,
            share_audio: false,
            share_clipboard: false,
            max_fps: 60,
            lock_after_session: true,
            allow_power: false,
            cloud: CloudChoice::Own,
            notify_updates: false,
            keep_available: true,
            sleep_told: true,
            // La 0.4.0 no lo tenía.
            phone_alerts: true,
        };
        assert_eq!(saved.settings, expected);
        let written = serde_json::to_value(&saved).unwrap();
        assert!(keeps(&written, &old), "{written:#}");
    }

    #[test]
    fn almacen_danado_no_borra_nada() {
        let folder = Folder::new();
        let store = Store::open(&folder.0, false).unwrap();
        let mut saved = store.load().unwrap();
        for n in 1..=3 {
            saved.peers.push(peer(n));
            store.save(&saved).unwrap();
        }
        let file = folder.0.join(FILE);
        let mut bytes = std::fs::read(&file).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        std::fs::write(&file, &bytes).unwrap();

        let recovered = store.load().unwrap();
        assert_eq!(recovered.seed, saved.seed);
        assert_eq!(recovered.peers.len(), 3, "falta el último que se emparejó");
        assert_eq!(folder.damaged(), 1);
        assert_eq!(store.load().unwrap().peers.len(), 3);
        assert_eq!(folder.damaged(), 1, "ya vuelve a haber un archivo sano");

        // Si lo que se daña es la copia, no se nota: el principal es el que cuenta.
        std::fs::write(folder.0.join(BACKUP), b"basura").unwrap();
        assert_eq!(store.load().unwrap().peers.len(), 3);

        // Los dos dañados: se empieza de nuevo, pero se conservan.
        for name in [FILE, BACKUP] {
            std::fs::write(folder.0.join(name), b"basura").unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
        let fresh = store.load().unwrap();
        assert!(fresh.peers.is_empty() && fresh.seed != saved.seed);
        assert_eq!(folder.damaged(), 3, "{:?}", folder.files());
    }

    #[test]
    fn un_corte_al_guardar_no_pierde_lo_anterior() {
        let folder = Folder::new();
        let store = Store::open(&folder.0, false).unwrap();
        let mut saved = store.load().unwrap();
        saved.peers.push(peer(1));
        store.save(&saved).unwrap();
        // Se cortó la luz a mitad de escribir el nuevo.
        std::fs::write(folder.0.join(DRAFT), b"a medias").unwrap();
        assert_eq!(store.load().unwrap().peers.len(), 1);
        store.save(&saved).unwrap();
        // Y si se pierde uno de los dos, el otro tiene lo mismo.
        std::fs::remove_file(folder.0.join(FILE)).unwrap();
        let again = store.load().unwrap();
        assert_eq!((again.seed, again.peers.len()), (saved.seed, 1));
    }

    /// La versión nueva guardó algo que esta no entiende, y no funcionó. Al volver, los dispositivos siguen aquí.
    #[test]
    fn al_volver_a_la_version_anterior_no_se_pierde_a_nadie() {
        let after = |keep: bool, change: fn(&mut serde_json::Value)| {
            let folder = Folder::new();
            let store = Store::open(&folder.0, false).unwrap();
            let mut before = store.load().unwrap();
            before.peers.extend([peer(1), peer(2)]);
            store.save(&before).unwrap();
            if keep {
                Store::keep_for_return(&folder.0).unwrap();
            }
            let mut json = serde_json::to_value(&before).unwrap();
            change(&mut json);
            let bytes = protect(&serde_json::to_vec(&json).unwrap()).unwrap();
            [FILE, BACKUP].iter().for_each(|name| std::fs::write(folder.0.join(name), &bytes).unwrap());
            let loaded = store.load().unwrap();
            let again = store.load().unwrap();
            assert_eq!((again.seed, again.peers.len()), (loaded.seed, loaded.peers.len()), "ya se arregló");
            (loaded.seed == before.seed, loaded.peers.len())
        };
        // Un campo de más no molesta.
        assert_eq!(after(false, |json| json["settings"]["color"] = "azul".into()), (true, 2));
        let unreadable: [fn(&mut serde_json::Value); 2] = [
            |json| json["peers"][1]["kind"] = "tablet".into(),
            |json| json["settings"]["max_fps"] = "auto".into(),
        ];
        for change in unreadable {
            assert_eq!(after(true, change), (true, 2));
            assert_eq!(after(false, change), (false, 0), "sin la copia habría que unirlos otra vez");
        }

        let folder = Folder::new();
        std::fs::create_dir_all(&folder.0).unwrap();
        assert!(Store::keep_for_return(&folder.0).is_err(), "no hay nada que guardar");
        std::fs::write(folder.0.join(FILE), b"basura").unwrap();
        assert!(Store::keep_for_return(&folder.0).is_err());
        assert_eq!(folder.files(), [FILE], "una copia que no sirve es peor que ninguna");
    }

    /// El instalador la borra al terminar la prueba, y la busca con ese nombre.
    #[test]
    fn la_copia_esta_donde_la_busca_el_instalador() {
        let paths = mirror_setup::names::Paths {
            program: PathBuf::new(),
            data: PathBuf::from(r"C:\ProgramData\Slipcast"),
            shortcut: PathBuf::new(),
            desktop: PathBuf::new(),
        };
        assert_eq!(paths.kept_data(), paths.data.join(KEPT));
    }

    /// Al desinstalar hay que saber quién era este PC sin cambiar nada.
    #[test]
    fn se_puede_mirar_sin_tocar() {
        let folder = Folder::new();
        assert!(Store::peek(&folder.0).unwrap().is_none() && !folder.0.exists());
        let store = Store::open(&folder.0, false).unwrap();
        assert!(Store::peek(&folder.0).unwrap().is_none() && folder.files().is_empty());
        let seed = store.load().unwrap().seed;
        std::fs::write(folder.0.join(FILE), b"basura").unwrap();
        assert_eq!(Store::peek(&folder.0).unwrap().unwrap().seed, seed, "queda la copia");
        std::fs::write(folder.0.join(BACKUP), b"basura").unwrap();
        assert!(Store::peek(&folder.0).is_err());
        assert_eq!(folder.files(), [BACKUP, FILE]);
    }

    #[test]
    fn si_el_disco_no_deja_leer_no_se_crea_otra_identidad() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = Folder::new();
        let store = Store::open(&folder.0, false).unwrap();
        let seed = store.load().unwrap().seed;
        let file = folder.0.join(FILE);
        let busy = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        assert!(store.load().is_err());
        drop(busy);
        assert_eq!(store.load().unwrap().seed, seed);
        assert_eq!(folder.damaged(), 0);
    }

    /// Dentro están las claves: otra cuenta de este equipo no debe poder ni mirar.
    #[test]
    fn la_carpeta_del_servicio_nace_cerrada() {
        let folder = Folder::new();
        let closed = folder.0.join("datos");
        Store::open(&closed, true).unwrap();
        let listed = std::fs::read_dir(&closed);
        // Su dueño siempre puede cambiar los permisos: hace falta para poder borrarla.
        let open = SecurityDescriptor::from_sddl("D:(A;OICI;FA;;;WD)").unwrap();
        let reopened = unsafe {
            SetFileSecurityW(&HSTRING::from(closed.as_path()), DACL_SECURITY_INFORMATION, open.raw())
        };
        assert!(reopened.as_bool());
        match listed {
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::PermissionDenied),
            Ok(_) => assert!(unsafe { IsUserAnAdmin() }.as_bool(), "cualquiera puede entrar"),
        }
    }
    windows::core::link!("shell32.dll" "system" fn IsUserAnAdmin() -> windows::core::BOOL);
}
