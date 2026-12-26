//! Cerrar los programas que se ejecutan desde una carpeta.

use super::Plain;
use crate::names::{is_inside, APP_EXE};
use mirror_proto::language::both;
use std::io;
use std::path::{Path, PathBuf};
use windows::core::{Owned, PWSTR};
use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

/// Devuelve las sesiones de Windows donde estaba abierta la app.
pub fn close(dir: &Path, spared: &[u32]) -> io::Result<Vec<u32>> {
    let mut sessions = Vec::new();
    // Uno que se está cerrando puede dejar otro abierto: se repite hasta que no quede ninguno.
    for _ in 0..5 {
        let mut found = false;
        for pid in pids()?.into_iter().filter(|pid| !spared.contains(pid)) {
            let Some(exe) = image(pid).filter(|exe| is_inside(dir, exe)) else { continue };
            found = true;
            let mut session = 0;
            let is_app = exe.file_name().is_some_and(|name| name.eq_ignore_ascii_case(APP_EXE));
            if is_app && unsafe { ProcessIdToSessionId(pid, &mut session) }.is_ok() {
                sessions.push(session);
            }
            end(pid)?;
        }
        if !found {
            sessions.sort_unstable();
            sessions.dedup();
            return Ok(sessions);
        }
    }
    Err(io::Error::other(both("se vuelve a abrir solo", "it keeps opening again")))
}

fn end(pid: u32) -> io::Result<()> {
    unsafe {
        let process = match OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) {
            Ok(process) => Owned::new(process),
            // Terminó por su cuenta entre una cosa y otra.
            Err(_) if image(pid).is_none() => return Ok(()),
            Err(error) => return Err(error).plain(),
        };
        let ended = TerminateProcess(*process, 0);
        if WaitForSingleObject(*process, 5000) == WAIT_OBJECT_0 {
            return Ok(());
        }
        ended.plain()
    }
}

fn pids() -> io::Result<Vec<u32>> {
    let mut pids = Vec::new();
    unsafe {
        let snapshot = Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).plain()?);
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(*snapshot, &mut entry);
        while more.is_ok() {
            pids.push(entry.th32ProcessID);
            more = Process32NextW(*snapshot, &mut entry);
        }
    }
    Ok(pids)
}

fn image(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let mut buffer = vec![0u16; 32768];
        let mut len = buffer.len() as u32;
        QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut len)
            .ok()?;
        Some(String::from_utf16_lossy(buffer.get(..len as usize)?).into())
    }
}
