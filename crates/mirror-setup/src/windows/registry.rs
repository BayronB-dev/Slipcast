//! Valores del registro, bajo la clave raíz que se indique.

use super::Plain;
use crate::system::{Data, Value};
use std::io;
use windows::core::{Owned, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::{
    RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetValueExW, HKEY, KEY_SET_VALUE,
    REG_BINARY, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RRF_NOEXPAND, RRF_RT_ANY,
};

pub fn read(root: HKEY, value: Value) -> io::Result<Option<Data>> {
    let (key, name) = (HSTRING::from(value.key), HSTRING::from(value.name));
    let mut bytes = vec![0u8; 1024];
    loop {
        let (mut kind, mut len) = (REG_VALUE_TYPE::default(), bytes.len() as u32);
        let flags = RRF_RT_ANY | RRF_NOEXPAND;
        let result = unsafe {
            RegGetValueW(
                root,
                &key,
                &name,
                flags,
                Some(&mut kind),
                Some(bytes.as_mut_ptr() as _),
                Some(&mut len),
            )
        };
        match result {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
            ERROR_MORE_DATA => bytes.resize(bytes.len() * 4, 0),
            result => {
                result.ok().plain()?;
                bytes.truncate(len as usize);
                return Ok(Some(parse(kind, bytes)));
            }
        }
    }
}

fn parse(kind: REG_VALUE_TYPE, bytes: Vec<u8>) -> Data {
    match (kind, bytes.as_slice()) {
        (REG_DWORD, &[a, b, c, d]) => Data::Number(u32::from_le_bytes([a, b, c, d])),
        (REG_SZ, bytes) => {
            let units: Vec<u16> = bytes.as_chunks().0.iter().copied().map(u16::from_le_bytes).collect();
            Data::Text(String::from_utf16_lossy(&units).trim_end_matches('\0').into())
        }
        _ => Data::Binary(bytes),
    }
}

pub fn write(root: HKEY, value: Value, data: Option<&Data>) -> io::Result<()> {
    let (key, name) = (HSTRING::from(value.key), HSTRING::from(value.name));
    let (kind, bytes) = match data {
        None => return missing_is_fine(unsafe { RegDeleteKeyValueW(root, &key, &name) }),
        Some(Data::Number(number)) => (REG_DWORD, number.to_le_bytes().to_vec()),
        Some(Data::Binary(bytes)) => (REG_BINARY, bytes.clone()),
        Some(Data::Text(text)) => {
            (REG_SZ, text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect())
        }
    };
    unsafe {
        let mut opened = HKEY::default();
        let (none, options) = (PCWSTR::null(), REG_OPTION_NON_VOLATILE);
        RegCreateKeyExW(root, &key, None, none, options, KEY_SET_VALUE, None, &mut opened, None)
            .ok()
            .plain()?;
        let opened = Owned::new(opened);
        RegSetValueExW(*opened, &name, None, kind, Some(&bytes)).ok().plain()
    }
}

pub fn remove_key(root: HKEY, key: &str) -> io::Result<()> {
    missing_is_fine(unsafe { RegDeleteTreeW(root, &HSTRING::from(key)) })
}

fn missing_is_fine(result: WIN32_ERROR) -> io::Result<()> {
    match result {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
        other => other.ok().plain(),
    }
}
