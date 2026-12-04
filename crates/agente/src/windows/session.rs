//! Sesiones de usuario de Windows: cuáles hay y cómo abrir un programa en ellas.
//! Todo requiere correr como `LocalSystem`.

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::RemoteDesktop::{
    WTSActive, WTSEnumerateSessionsW, WTSFreeMemory, WTSQueryUserToken, WTS_SESSION_INFOW,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessAsUserW, TerminateProcess, WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT,
    PROCESS_INFORMATION, STARTUPINFOW,
};

use super::supervisor::{Process, Sessions};

/// Argumento con el que la aplicación sabe que la abrió el servicio.
const FLAG: &str = "--servicio";

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Abre `app` en las sesiones con un usuario delante.
pub struct Desktop {
    pub app: PathBuf,
}

pub struct Running(OwnedHandle);

impl Process for Running {
    fn running(&mut self) -> bool {
        // SAFETY: el identificador del proceso es válido mientras viva `self`; con un
        // plazo de 0 la llamada no bloquea.
        let state = unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) };
        state == WAIT_TIMEOUT
    }

    fn kill(&mut self) {
        // SAFETY: identificador válido, obtenido al crear el proceso, con permiso total.
        unsafe { TerminateProcess(self.0.as_raw_handle(), 0) };
    }
}

fn active_sessions() -> io::Result<BTreeSet<u32>> {
    let mut list: *mut WTS_SESSION_INFOW = null_mut();
    let mut count = 0_u32;
    // SAFETY: `list` y `count` son destinos válidos; el servidor local se indica con
    // un identificador nulo. La memoria devuelta se libera más abajo.
    check(unsafe { WTSEnumerateSessionsW(null_mut(), 0, 1, &mut list, &mut count) })?;
    // SAFETY: Windows devuelve `count` elementos contiguos a partir de `list`, que
    // siguen vivos hasta `WTSFreeMemory`.
    let entries = unsafe { std::slice::from_raw_parts(list, count as usize) };
    let active = entries
        .iter()
        // La sesión 0 es la de los servicios.
        .filter(|s| s.State == WTSActive && s.SessionId != 0)
        .map(|s| s.SessionId)
        .collect();
    // SAFETY: `list` la reservó `WTSEnumerateSessionsW` y no se vuelve a usar.
    unsafe { WTSFreeMemory(list.cast::<c_void>()) };
    Ok(active)
}

/// Bloque de entorno del usuario, liberado al soltarlo.
struct Environment(*mut c_void);

impl Drop for Environment {
    fn drop(&mut self) {
        // SAFETY: el puntero lo devolvió `CreateEnvironmentBlock` y se libera una vez.
        unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

/// Arranca `app` con los permisos del usuario de `session`, nunca con los del servicio.
fn start_as_user(session: u32, app: &Path) -> io::Result<OwnedHandle> {
    let mut raw: HANDLE = null_mut();
    // SAFETY: `raw` es un destino válido para el identificador del testigo.
    check(unsafe { WTSQueryUserToken(session, &mut raw) })?;
    // SAFETY: la llamada anterior tuvo éxito, así que `raw` es un identificador
    // abierto del que ahora somos dueños.
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };

    let mut block: *mut c_void = null_mut();
    // SAFETY: `block` es un destino válido y `token` sigue abierto.
    check(unsafe { CreateEnvironmentBlock(&mut block, token.as_raw_handle(), 0) })?;
    let environment = Environment(block);

    let program = wide(app);
    let mut command = wide(format!("\"{}\" {FLAG}", app.display()));
    let folder = wide(app.parent().unwrap_or(Path::new(".")));
    let mut desktop = wide("winsta0\\default");
    // SAFETY: `STARTUPINFOW` y `PROCESS_INFORMATION` son estructuras de C para las
    // que todos los bytes a cero son un valor válido.
    let (mut startup, mut created): (STARTUPINFOW, PROCESS_INFORMATION) =
        unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
    startup.cb = u32::try_from(std::mem::size_of::<STARTUPINFOW>()).unwrap_or(0);
    startup.lpDesktop = desktop.as_mut_ptr();
    // SAFETY: todas las cadenas terminan en cero y viven durante la llamada; `command`
    // y `desktop` son modificables, como exige la función; el bloque de entorno es
    // Unicode, según indica la bandera; no se heredan identificadores.
    check(unsafe {
        CreateProcessAsUserW(
            token.as_raw_handle(),
            program.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_UNICODE_ENVIRONMENT,
            environment.0,
            folder.as_ptr(),
            &startup,
            &mut created,
        )
    })?;
    // SAFETY: al tener éxito, ambos identificadores están abiertos y son nuestros.
    let (process, _thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(created.hProcess),
            OwnedHandle::from_raw_handle(created.hThread),
        )
    };
    Ok(process)
}

impl Sessions for Desktop {
    type Process = Running;

    fn active(&mut self) -> io::Result<BTreeSet<u32>> {
        active_sessions()
    }

    fn start(&mut self, session: u32) -> io::Result<Running> {
        start_as_user(session, &self.app).map(Running)
    }
}
