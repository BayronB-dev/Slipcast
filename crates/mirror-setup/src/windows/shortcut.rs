//! El acceso directo a la app, el mismo en el menú Inicio y en el escritorio.

use super::with_com;
use crate::names::APP_ID;
use std::io;
use std::path::Path;
use windows::core::{Interface, HSTRING};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

pub fn write(path: &Path, target: &Path) -> io::Result<()> {
    let target = &HSTRING::from(target);
    with_com(|| unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(target)?;
        link.SetIconLocation(target, 0)?;
        link.SetDescription(&HSTRING::from("Tu PC y tu celular, cada uno en la pantalla del otro"))?;
        // Windows solo muestra los avisos de una app si su identificador está en el menú Inicio.
        let properties: IPropertyStore = link.cast()?;
        properties.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(APP_ID))?;
        properties.Commit()?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(path), true)
    })
}
