use std::env;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

use base64::{Engine, engine::general_purpose::STANDARD};

const PROMPT_SETUP: &str = r#"
$global:AgentWorkbenchOriginalPrompt = $function:prompt
function global:prompt {
    $location = $ExecutionContext.SessionState.Path.CurrentLocation
    if ($location.Provider.Name -eq 'FileSystem') {
        $escape = [string][char]27
        $cwd = $escape + ']9;9;' + $location.ProviderPath + $escape + '\'
        $cwd + (& $global:AgentWorkbenchOriginalPrompt)
    } else {
        & $global:AgentWorkbenchOriginalPrompt
    }
}
"#;

pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

pub fn powershell() -> io::Result<Launch> {
    let program = env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|root| root.join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .filter(|program| program.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "找不到 Windows PowerShell"))?;
    let encoded = STANDARD.encode(
        PROMPT_SETUP
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    Ok(Launch {
        program,
        args: vec![
            "-NoLogo".into(),
            "-NoProfile".into(),
            "-NoExit".into(),
            "-EncodedCommand".into(),
            encoded.into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_windows_powershell_with_interactive_prompt_tracking() {
        let launch = powershell().unwrap();
        assert!(launch.program.is_absolute());
        assert_eq!(launch.program.file_name().unwrap(), "powershell.exe");
        assert!(launch.args.contains(&OsString::from("-NoExit")));
    }
}
