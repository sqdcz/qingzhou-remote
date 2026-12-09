//! 轻舟远程 · 服务端（独立入口，仅用于专门部署服务器的场景）
//!
//! 客户端启动时会在后台自动拉起内置服务端，绝大多数用户不需要单独跑这个。

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let role = args.get(1).map(|s| s.as_str()).unwrap_or("all");
    let result = if role == "account" {
        qzoj_server::account_command(&args[2..])
    } else {
        qzoj_server::run(role)
    };
    if let Err(e) = result {
        eprintln!("服务端启动失败：{e}");
        std::process::exit(1);
    }
}
