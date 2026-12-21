use crate::DesktopError;
use std::process::Command;

/// Browsers a page opens in when they're in front ("open Chrome and go to chess.com"): otherwise
/// it's the user's default one.
const BROWSERS: &[&str] = &["Google Chrome", "Safari", "Arc", "Firefox", "Brave Browser", "Microsoft Edge", "Zen", "Vivaldi", "Opera", "Chromium", "Dia", "Orion"];

pub fn open_url(url: &str, front: Option<&str>) -> Result<String, DesktopError> {
    let url = if url.contains("://") || url.starts_with("mailto:") { url.to_string() } else { format!("https://{url}") };
    let browser = front.filter(|f| BROWSERS.contains(f) && url.starts_with("http"));
    browser.map_or_else(|| open(&[&url]), |b| open(&["-a", b, &url])).map(|()| format!("opened {url}"))
}

pub fn open_app(name: &str) -> Result<String, DesktopError> {
    open(&["-a", name]).map(|()| format!("opened {name}"))
}

fn open(args: &[&str]) -> Result<(), DesktopError> {
    let out = Command::new("open").args(args).output().map_err(|e| DesktopError::Failed(e.to_string()))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(DesktopError::Failed(String::from_utf8_lossy(&out.stderr).trim().to_string()))
    }
}

/// The frontmost app's pid from Launch Services; used when Accessibility can't say (some
/// apps don't answer the system-wide focus query).
pub fn frontmost_pid() -> Option<i32> {
    let front = Command::new("lsappinfo").arg("front").output().ok()?;
    let asn = String::from_utf8_lossy(&front.stdout).trim().to_string();
    let info = Command::new("lsappinfo").args(["info", "-only", "pid", &asn]).output().ok()?;
    parse_pid(&String::from_utf8_lossy(&info.stdout))
}

fn parse_pid(info: &str) -> Option<i32> {
    let rest = &info[info.find("pid")? + 3..];
    rest.trim_start_matches([' ', '=', '"']).split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_lsappinfo_pid_formats() {
        assert_eq!(super::parse_pid("\"pid\"=63435\n"), Some(63435));
        assert_eq!(super::parse_pid("    pid = 812 !cgsConnection"), Some(812));
        assert_eq!(super::parse_pid("nothing"), None);
    }
}
