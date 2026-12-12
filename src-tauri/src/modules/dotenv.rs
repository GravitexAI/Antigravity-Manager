//! [GravitexAI] 启动时加载 `.env`：依次找程序所在目录、当前目录、当前目录的上一级（本地开发）。
//! 同一个变量以先找到的为准。
//! 格式：`KEY=VALUE`，`#` 开头为注释，值两边的单/双引号会去掉；已存在的环境变量不覆盖。

use std::path::{Path, PathBuf};

pub fn load_beside_executable() {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        candidates.push(dir.join(".env"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        // 本地开发（npm run tauri dev）时当前目录是 src-tauri，.env 放在仓库根目录
        for p in [cwd.join(".env"), cwd.join("..").join(".env")] {
            if !candidates.contains(&p) {
                candidates.push(p);
            }
        }
    }
    for path in candidates {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let n = apply(&text);
            eprintln!("[Env] loaded {} variables from {}", n, path.display());
        }
    }
}

/// 解析并写入环境变量，返回实际设置的个数
fn apply(text: &str) -> usize {
    let mut count = 0;
    for (key, value) in parse(text) {
        if std::env::var_os(&key).is_none() {
            // 启动最早期、尚未起任何线程时调用
            #[allow(unused_unsafe)]
            unsafe {
                std::env::set_var(&key, &value);
            }
            count += 1;
        }
    }
    count
}

fn parse(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (k, v) = line.split_once('=')?;
            let k = k.trim();
            if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            let v = v.trim();
            let v = if v.len() >= 2
                && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
            {
                &v[1..v.len() - 1]
            } else {
                v
            };
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_env_lines() {
        let got = parse(
            "# comment\nSQL_DSN=root:a@b@tcp(h:3306)/db?x=1\nexport PORT=8045\nQ=\"quoted value\"\n bad key=1\nEMPTY=\n",
        );
        assert_eq!(
            got,
            vec![
                ("SQL_DSN".into(), "root:a@b@tcp(h:3306)/db?x=1".into()),
                ("PORT".into(), "8045".into()),
                ("Q".into(), "quoted value".into()),
                ("EMPTY".into(), "".into()),
            ]
        );
    }
}
