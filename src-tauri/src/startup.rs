#[cfg(windows)]
mod imp {
    use winreg::enums::*;
    use winreg::RegKey;

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "LLMQuotaWidget";

    pub fn is_enabled() -> bool {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let Ok(key) = hkcu.open_subkey_with_flags(RUN_KEY, KEY_READ) else {
            return false;
        };
        let val: Result<String, _> = key.get_value(VALUE_NAME);
        val.map(|v| !v.trim().is_empty()).unwrap_or(false)
    }

    pub fn set_enabled(enabled: bool) -> Result<(), String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu
            .create_subkey(RUN_KEY)
            .map_err(|e| format!("Failed to open Run registry key: {e}"))?;
        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Failed to locate executable: {e}"))?;
            let cmd = format!("\"{}\"", exe.display());
            key.set_value(VALUE_NAME, &cmd)
                .map_err(|e| format!("Failed to enable startup: {e}"))?;
        } else {
            let _ = key.delete_value(VALUE_NAME);
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn is_enabled() -> bool {
        false
    }
    pub fn set_enabled(_enabled: bool) -> Result<(), String> {
        Ok(())
    }
}

pub use imp::{is_enabled, set_enabled};
