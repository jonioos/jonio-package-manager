//! Read Flatpak bundle metadata without executing or installing the bundle.
use libloading::Library;
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    os::unix::ffi::OsStrExt,
    path::Path,
};

#[derive(Clone, Debug)]
pub struct BundleInfo {
    pub name: String,
    pub arch: String,
    pub branch: String,
    pub is_app: bool,
    pub icon: Option<Vec<u8>>,
}

/// The libraries are loaded at runtime so JPM can still run on systems without Flatpak.
pub fn read(path: &Path) -> Result<BundleInfo, String> {
    // All pointers returned by GLib are checked, copied before unref, and kept within
    // the lifetime of the loaded libraries. The bundle itself is parsed by libflatpak.
    unsafe {
        let flatpak = Library::new("libflatpak.so.0")
            .map_err(|_| "Per leggere i bundle serve Flatpak (libflatpak).".to_owned())?;
        let gio = Library::new("libgio-2.0.so.0").map_err(|e| e.to_string())?;
        let gobject = Library::new("libgobject-2.0.so.0").map_err(|e| e.to_string())?;
        let glib = Library::new("libglib-2.0.so.0").map_err(|e| e.to_string())?;
        let file_new = gio
            .get::<unsafe extern "C" fn(*const c_char) -> *mut c_void>(b"g_file_new_for_path\0")
            .map_err(|e| e.to_string())?;
        let bundle_new = flatpak
            .get::<unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> *mut c_void>(
                b"flatpak_bundle_ref_new\0",
            )
            .map_err(|e| e.to_string())?;
        let unref = gobject
            .get::<unsafe extern "C" fn(*mut c_void)>(b"g_object_unref\0")
            .map_err(|e| e.to_string())?;
        let free_error = glib
            .get::<unsafe extern "C" fn(*mut c_void)>(b"g_error_free\0")
            .map_err(|e| e.to_string())?;
        let get_data = glib
            .get::<unsafe extern "C" fn(*mut c_void, *mut usize) -> *const u8>(
                b"g_bytes_get_data\0",
            )
            .map_err(|e| e.to_string())?;
        let bytes_unref = glib
            .get::<unsafe extern "C" fn(*mut c_void)>(b"g_bytes_unref\0")
            .map_err(|e| e.to_string())?;
        let get_name = flatpak
            .get::<unsafe extern "C" fn(*mut c_void) -> *const c_char>(b"flatpak_ref_get_name\0")
            .map_err(|e| e.to_string())?;
        let get_arch = flatpak
            .get::<unsafe extern "C" fn(*mut c_void) -> *const c_char>(b"flatpak_ref_get_arch\0")
            .map_err(|e| e.to_string())?;
        let get_branch = flatpak
            .get::<unsafe extern "C" fn(*mut c_void) -> *const c_char>(b"flatpak_ref_get_branch\0")
            .map_err(|e| e.to_string())?;
        let get_kind = flatpak
            .get::<unsafe extern "C" fn(*mut c_void) -> c_int>(b"flatpak_ref_get_kind\0")
            .map_err(|e| e.to_string())?;
        let get_icon = flatpak
            .get::<unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void>(
                b"flatpak_bundle_ref_get_icon\0",
            )
            .map_err(|e| e.to_string())?;
        let path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| "Percorso non valido".to_owned())?;
        let file = file_new(path.as_ptr());
        if file.is_null() {
            return Err("Impossibile aprire il bundle Flatpak".into());
        }
        let mut error = std::ptr::null_mut();
        let bundle = bundle_new(file, &mut error);
        unref(file);
        if bundle.is_null() {
            if !error.is_null() {
                free_error(error);
            }
            return Err("Bundle Flatpak non valido o non leggibile".into());
        }
        let string = |ptr: *const c_char| -> Option<String> {
            if ptr.is_null() {
                None
            } else {
                CStr::from_ptr(ptr).to_str().ok().map(str::to_owned)
            }
        };
        let result = (|| {
            let name = string(get_name(bundle)).ok_or("Identificativo Flatpak mancante")?;
            let arch = string(get_arch(bundle)).ok_or("Architettura Flatpak mancante")?;
            let branch = string(get_branch(bundle)).ok_or("Versione Flatpak mancante")?;
            let mut icon = None;
            for size in [128, 64] {
                let bytes = get_icon(bundle, size);
                if !bytes.is_null() {
                    let mut len = 0usize;
                    let ptr = get_data(bytes, &mut len);
                    if !ptr.is_null() && len <= 8 * 1024 * 1024 {
                        icon = Some(std::slice::from_raw_parts(ptr, len).to_vec());
                    }
                    bytes_unref(bytes);
                    if icon.is_some() {
                        break;
                    }
                }
            }
            Ok(BundleInfo {
                name,
                arch,
                branch,
                is_app: get_kind(bundle) == 0,
                icon,
            })
        })();
        unref(bundle);
        if !error.is_null() {
            free_error(error);
        }
        result.map_err(str::to_owned)
    }
}
