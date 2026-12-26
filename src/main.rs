use clap::Parser;
use heng_engine::{run, HengArgs};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(name = "heng", version, about)]
struct Cli {
    /// 工具所在的 Git 仓库根目录，默认使用当前目录
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    #[command(flatten)]
    args: HengArgs,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let root = cli.root.or_else(|| std::env::current_dir().ok());
    run(cli.args, root).into()
}
