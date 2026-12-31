//! Prints launch arguments or makes a handover, for the end-to-end test.
use shiftover::*;
fn main() {
    let config = Config::load();
    if std::env::args().nth(1).as_deref() == Some("saved") {
        let chats = history::History::default().scan(&config.accounts);
        let chat = chats.last().unwrap();
        let account = config.accounts.iter().find(|a| a.id == chat.account).unwrap();
        println!("{}\n{}\n{}", chat.title, chat.project, make_handover(account, &chat.session(), 10.0).unwrap().0.display());
        return println!("{}", continue_args(account, chat, "").unwrap().join("\n"));
    }
    if std::env::args().nth(1).as_deref() == Some("handover") {
        let sessions = load_sessions(1e6, now());
        let (path, asked) = make_handover(&config.accounts[0], latest_session("one", &sessions).unwrap(), 10.0).unwrap();
        println!("{}\n{asked}", path.display());
    } else {
        let sheet = std::env::args().nth(2).map(std::path::PathBuf::from);
        let which = config.accounts.iter().find(|a| Some(&a.id) == std::env::args().nth(1).as_ref()).unwrap();
        println!("{}", claude_args(which, sheet.as_deref()).unwrap().join("\n"));
    }
}
