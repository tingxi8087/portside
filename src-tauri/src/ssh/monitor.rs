use super::{blocking, connection, error, Result};
use serde::Serialize;
use std::io::Read;

// The aggregate cpu row includes guest time in user/nice already.
const SAMPLE: &str = r#"export LC_ALL=C
awk '/^cpu / {for(i=2;i<=9;i++) total+=$i; idle=$5+$6}
     /^MemTotal:/ {mem=$2}
     /^MemAvailable:/ {avail=$2; found=1}
     END {if (!total || !mem || !found) exit 1;
          printf "%.0f %.0f %.0f %.0f\n",total,idle,mem,avail}' /proc/stat /proc/meminfo || exit 1"#;
const DISK: &str = r#"
df -kP / | awk 'NR==2 {print $2,$3}'"#;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    cpu_total: u64,
    cpu_idle: u64,
    memory: Space,
    disk: Option<Space>,
}

#[derive(Serialize)]
struct Space {
    total: u64,
    used: u64,
}

fn space(total: u64, used: u64) -> Option<Space> {
    if total == 0 || used > total {
        return None;
    }
    Some(Space {
        total: total.checked_mul(1024)?,
        used: used.checked_mul(1024)?,
    })
}

fn numbers<const N: usize>(line: &str) -> Option<[u64; N]> {
    let mut fields = line.split_whitespace();
    let mut values = [0; N];
    for value in &mut values {
        *value = fields.next()?.parse().ok()?;
    }
    fields.next().is_none().then_some(values)
}

fn parse(output: &str) -> Option<Sample> {
    let mut lines = output.lines();
    let [cpu_total, cpu_idle, total, available] = numbers(lines.next()?)?;
    if cpu_total == 0 || cpu_idle > cpu_total {
        return None;
    }
    Some(Sample {
        cpu_total,
        cpu_idle,
        memory: space(total, total.checked_sub(available)?)?,
        disk: lines
            .next()
            .and_then(numbers)
            .and_then(|[total, used]| space(total, used)),
    })
}

#[tauri::command]
pub async fn ssh_monitor(server_id: String, include_disk: bool) -> Result<Sample> {
    blocking(move || {
        let conn = connection(&server_id)?;
        let mut channel = conn.session.channel_session().map_err(error)?;
        let command = if include_disk {
            format!("{SAMPLE}{DISK}")
        } else {
            SAMPLE.to_owned()
        };
        channel.exec(&command).map_err(error)?;
        let mut output = String::new();
        channel
            .by_ref()
            .take(1025)
            .read_to_string(&mut output)
            .map_err(error)?;
        if output.len() > 1024 {
            return Err("服务器返回了意外的监控数据".into());
        }
        channel.wait_close().map_err(error)?;
        if channel.exit_status().map_err(error)? != 0 {
            return Err("无法读取 Linux 系统指标，请检查服务器是否支持 /proc 和 awk".into());
        }
        parse(&output).ok_or_else(|| "服务器监控数据格式异常".into())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_sample_with_optional_disk() {
        let sample = parse("1000 400 1024 256\n2048 123\n").unwrap();
        assert_eq!(sample.memory.used, 768 * 1024);
        assert_eq!(sample.disk.unwrap().used, 123 * 1024);
        assert!(parse("1000 400 1024 256\n").unwrap().disk.is_none());
        assert!(parse("1000 400 10 11").is_none());
    }
}
