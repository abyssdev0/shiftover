//! Opens Claude Code in a new window from a handover sheet, for the Windows test.
use shiftover::*;
fn main() {
    let account = Account { id: "two".into(), name: "x".into(), dir: "~/.claude-second".into() };
    let sheet = data_dir().join("handovers").join("t.md");
    std::fs::write(&sheet, "x").unwrap();
    let args = claude_args(&account, Some(&sheet)).unwrap();
    println!("{:?}", open_console(&args, &std::env::args().nth(1).unwrap(), Some(&account)));
    println!("{:?}", account_status(&account));
    std::thread::sleep(std::time::Duration::from_secs(4));
}
