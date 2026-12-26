//! Lo que Windows enseña de Slipcast a todas las cuentas va dentro del programa, y cada una lo lee en su idioma.
#![cfg(windows)]

use mirror_setup::package::Package;
use mirror_setup::shown::{Shown, ALL};
use mirror_setup::windows::reference;
use std::path::Path;
use windows::core::{Owned, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_AS_DATAFILE};

windows::core::link!("user32.dll" "system" fn LoadStringW(module: HMODULE, number: u32, text: PWSTR, len: i32) -> i32);
windows::core::link!("kernel32.dll" "system" fn SetThreadPreferredUILanguages(flags: u32, languages: PCWSTR, count: *mut u32) -> BOOL);

const MUI_LANGUAGE_NAME: u32 = 8;

/// Lo que lee de ese programa una cuenta con Windows en ese idioma.
fn read(program: &Path, number: u16, language: &str) -> String {
    let program = HSTRING::from(program);
    let language: Vec<u16> = language.encode_utf16().chain([0, 0]).collect();
    // El idioma es solo de este hilo.
    let read = move || unsafe {
        assert!(SetThreadPreferredUILanguages(MUI_LANGUAGE_NAME, PCWSTR(language.as_ptr()), &mut 0).as_bool());
        let module = Owned::new(LoadLibraryExW(&program, None, LOAD_LIBRARY_AS_DATAFILE).unwrap());
        let mut text = [0u16; 512];
        let len = LoadStringW(*module, number.into(), PWSTR(text.as_mut_ptr()), text.len() as i32);
        String::from_utf16_lossy(&text[..len as usize])
    };
    std::thread::spawn(read).join().unwrap()
}

#[test]
fn cada_cuenta_lee_en_su_idioma_lo_que_windows_ensena_de_slipcast() {
    let host = Path::new(env!("CARGO_BIN_EXE_slipcast-host"));
    for text in &ALL {
        let Shown { number, text: (es, en) } = *text;
        assert_eq!(reference(host, text), format!("@{},-{number}", host.display()));
        for (language, expected) in
            [("es-ES", es), ("es-MX", es), ("es-419", es), ("en-US", en), ("en-GB", en)]
        {
            assert_eq!(read(host, number, language), expected, "{language}");
        }
    }
    let mut numbers = ALL.map(|text| text.number);
    numbers.sort_unstable();
    assert!(numbers.windows(2).all(|pair| pair[0] != pair[1]), "{numbers:?}");
}

/// Si algo falla al actualizar vuelve la versión anterior, que no lleva los textos: en Servicios saldría un error.
#[test]
fn con_un_programa_que_no_los_lleva_se_escriben() {
    let old = Path::new("D:/dev/entregas/0.4.4/slipcast.paquete");
    let folder = std::env::temp_dir().join(format!("mirror-textos-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut programs = vec![env!("CARGO_BIN_EXE_slipcast-prueba").into(), folder.join("no está.exe")];
    if let Ok(bytes) = std::fs::read(old) {
        let program = folder.join("slipcast-host.exe");
        let package = Package::open(&bytes).unwrap();
        std::io::copy(&mut package.host().unwrap(), &mut std::fs::File::create(&program).unwrap()).unwrap();
        programs.push(program);
    }
    for (program, text) in programs.iter().flat_map(|program| ALL.map(|text| (program, text))) {
        assert_eq!(reference(program, &text), text.text.0, "{}", program.display());
    }
    // También comprueba que se sueltan: si no, no se podrían borrar ni mover.
    std::fs::remove_dir_all(&folder).unwrap();
}
