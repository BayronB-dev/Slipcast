//! El firewall de Windows, con su propia API (`INetFwPolicy2`).

use super::{service, with_com};
use crate::system::Rule;
use std::io;
use windows::core::{Interface, BSTR, HSTRING};
use windows::Win32::Foundation::VARIANT_BOOL;
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, INetFwRules, NetFwPolicy2, NetFwRule, NET_FW_ACTION_ALLOW,
    NET_FW_ACTION_BLOCK, NET_FW_PROFILE2_ALL, NET_FW_RULE_DIR_IN, NET_FW_RULE_DIR_OUT,
};
use windows::Win32::System::Com::{CoCreateInstance, IDispatch, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::Variant::VARIANT;

/// `None` si el firewall está desactivado: su servicio no corre y la API no responde.
pub fn rules() -> io::Result<Option<Vec<Rule>>> {
    if !service::is_running("mpssvc")? {
        return Ok(None);
    }
    // Una regla rara de otro programa, que no se deje leer, no puede impedir la instalación.
    with_com(|| Ok(live()?.iter().filter_map(|rule| describe(rule).ok()).collect())).map(Some)
}

pub fn remove(which: &dyn Fn(&Rule) -> bool) -> io::Result<()> {
    with_com(|| {
        let mut doomed = live()?;
        doomed.retain(|rule| describe(rule).is_ok_and(|rule| which(&rule)));
        let all = all()?;
        for (n, rule) in doomed.iter().enumerate() {
            // Se borran por nombre y puede haber varias con el mismo: antes se le pone uno único.
            let name = BSTR::from(format!("Slipcast: regla por quitar {}-{n}", std::process::id()));
            unsafe {
                rule.SetName(&name)?;
                all.Remove(&name)?;
            }
        }
        Ok(())
    })
}

pub fn add(rule: &Rule) -> io::Result<()> {
    with_com(|| unsafe { all()?.Add(&build(rule)?) })
}

fn all() -> windows::core::Result<INetFwRules> {
    unsafe { CoCreateInstance::<_, INetFwPolicy2>(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?.Rules() }
}

/// Todas las reglas. Cambiar una de estas cambia el firewall al momento.
fn live() -> windows::core::Result<Vec<INetFwRule>> {
    let mut found = Vec::new();
    unsafe {
        let list: IEnumVARIANT = all()?._NewEnum()?.cast()?;
        loop {
            let (mut item, mut count) = ([VARIANT::default()], 0);
            list.Next(&mut item, &mut count).ok()?;
            if count == 0 {
                return Ok(found);
            }
            found.push(IDispatch::try_from(&item[0])?.cast()?);
        }
    }
}

pub(super) fn describe(rule: &INetFwRule) -> windows::core::Result<Rule> {
    unsafe {
        Ok(Rule {
            name: rule.Name()?.to_string(),
            // Las reglas sin programa, sin puertos o sin grupo responden con un error o con vacío.
            group: rule.Grouping().unwrap_or_default().to_string(),
            program: expand(&rule.ApplicationName().unwrap_or_default().to_string()),
            inbound: rule.Direction()? == NET_FW_RULE_DIR_IN,
            allow: rule.Action()? == NET_FW_ACTION_ALLOW,
            enabled: rule.Enabled()?.as_bool(),
            protocol: rule.Protocol()?,
            ports: rule.LocalPorts().unwrap_or_default().to_string(),
        })
    }
}

pub(super) fn build(rule: &Rule) -> windows::core::Result<INetFwRule> {
    unsafe {
        let new: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
        new.SetName(&BSTR::from(&rule.name))?;
        new.SetGrouping(&BSTR::from(&rule.group))?;
        new.SetApplicationName(&BSTR::from(&rule.program))?;
        // El protocolo va antes que los puertos: sin él, Windows los rechaza.
        new.SetProtocol(rule.protocol)?;
        new.SetLocalPorts(&BSTR::from(&rule.ports))?;
        new.SetDirection(if rule.inbound { NET_FW_RULE_DIR_IN } else { NET_FW_RULE_DIR_OUT })?;
        new.SetAction(if rule.allow { NET_FW_ACTION_ALLOW } else { NET_FW_ACTION_BLOCK })?;
        new.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        new.SetEnabled(VARIANT_BOOL::from(rule.enabled))?;
        Ok(new)
    }
}

fn expand(path: &str) -> String {
    if !path.contains('%') {
        return path.into();
    }
    let mut buffer = vec![0u16; 1024];
    let len = unsafe { ExpandEnvironmentStringsW(&HSTRING::from(path), Some(&mut buffer)) } as usize;
    match buffer.get(..len.saturating_sub(1)) {
        Some(expanded) if len > 0 => String::from_utf16_lossy(expanded),
        _ => path.into(),
    }
}
