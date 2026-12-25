//! Query requests run on a dedicated desktop worker. Export uses a fixed local
//! directory and a generated name. User-supplied strings only become CSV cells.
use crate::{
    client::Endpoint,
    geoip::GeoIpManager,
    history::{self, Query},
    monitor::Call,
};
use anyhow::{Context, Result, ensure};
use chrono::Local;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

fn fetch(endpoint: &Endpoint, root: &Path, legacy: bool, q: &Query) -> Result<Value> {
    if legacy {
        history::legacy(&root.join("usage.sqlite3"), q)
    } else {
        endpoint.request(Call::Query { query: q.clone() })
    }
}

fn cell(text: &str) -> String {
    let prefix = if text.trim_start().starts_with(['=', '+', '-', '@'])
        || text.starts_with(['\t', '\n', '\r'])
    {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", text.replace('"', "\"\""))
}
fn date(at: &Value) -> String {
    chrono::DateTime::from_timestamp_millis(at.as_i64().unwrap_or_default())
        .map(|d| d.with_timezone(&Local).to_rfc3339())
        .unwrap_or_default()
}
fn export(
    endpoint: &Endpoint,
    root: &Path,
    geoip: Option<&GeoIpManager>,
    legacy: bool,
    mut q: Query,
) -> Result<PathBuf> {
    q.offset = 0;
    let mut data = fetch(endpoint, root, legacy, &q)?;
    let dir = root.join("Exports");
    fs::create_dir_all(&dir)?;
    let dest = dir.join(format!(
        "FlowLens-{}.csv",
        Local::now().format("%Y%m%d-%H%M%S-%6f")
    ));
    let tmp = dest.with_extension("part");
    let mut file = BufWriter::new(File::create_new(&tmp)?);
    file.write_all(b"\xef\xbb\xbf")?;
    let events = q.kind == "events";
    let hosts = q.kind == "hosts";
    let list = if events {
        "events"
    } else if hosts {
        "hosts"
    } else {
        "apps"
    };
    if events {
        writeln!(file, "时间,级别,事件,详情,次数")?;
    } else {
        writeln!(
            file,
            "起始时间,结束时间,下载字节,上传字节,整机覆盖毫秒,应用覆盖毫秒"
        )?;
        for b in data["buckets"].as_array().context("缺少用量统计")? {
            writeln!(
                file,
                "{},{},{},{},{},{}",
                date(&b["at"]),
                date(&b["end"]),
                b["rx"],
                b["tx"],
                b["covered_ms"],
                b["app_ms"]
            )?;
        }
        if hosts {
            writeln!(
                file,
                "\n远端 IP,国家/地区,区域/城市,运营商,下载字节,上传字节"
            )?;
        } else {
            writeln!(file, "\n应用,下载字节,上传字节")?;
        }
    }
    loop {
        for row in data[list].as_array().context("缺少查询结果")? {
            if events {
                writeln!(
                    file,
                    "{},{},{},{},{}",
                    date(&row["at"]),
                    if row["warn"] == true {
                        "警告"
                    } else {
                        "信息"
                    },
                    cell(row["title"].as_str().unwrap_or_default()),
                    cell(row["detail"].as_str().unwrap_or_default()),
                    row["count"]
                )?;
            } else if hosts {
                let ip = row["name"].as_str().unwrap_or_default();
                let geo = geoip.and_then(|g| g.lookup_cached_only(ip));
                let country = geo.as_ref().map_or("", |g| g.zh.as_str());
                let loc = geo
                    .as_ref()
                    .map(|g| g.location_summary(false))
                    .unwrap_or_default();
                let isp = geo.as_ref().map_or("", |g| g.isp.as_str());
                writeln!(
                    file,
                    "{},{},{},{},{},{}",
                    cell(ip),
                    cell(country),
                    cell(&loc),
                    cell(isp),
                    row["rx"],
                    row["tx"]
                )?;
            } else {
                writeln!(
                    file,
                    "{},{},{}",
                    cell(row["name"].as_str().unwrap_or_default()),
                    row["rx"],
                    row["tx"]
                )?;
            }
        }
        if data["more"] != true {
            break;
        }
        q.offset += 100;
        ensure!(q.offset <= 100_000, "结果过多，请缩短日期范围");
        data = fetch(endpoint, root, legacy, &q)?;
    }
    file.flush()?;
    drop(file);
    fs::rename(&tmp, &dest)?;
    Ok(dest)
}
pub fn respond(
    endpoint: &Endpoint,
    root: &Path,
    geoip: Option<&GeoIpManager>,
    cmd: &str,
) -> String {
    let (action, raw) = cmd.split_once(':').unwrap_or_default();
    let req: Value = serde_json::from_str(raw).unwrap_or_default();
    let id = req["id"].clone();
    let legacy = req["legacy"] == true;
    let parsed = serde_json::from_value::<Query>(req).map_err(anyhow::Error::from);
    if action == "export" {
        let text = match parsed.and_then(|q| export(endpoint, root, geoip, legacy, q)) {
            Ok(dest) => format!("已导出到 {}", dest.display()),
            Err(e) => format!("导出失败 · {e}"),
        };
        return format!("toast({})", json!(text));
    }
    let (result, error) = match parsed.and_then(|q| {
        let mut res = fetch(endpoint, root, legacy, &q)?;
        if q.kind == "hosts"
            && let Some(geoip) = geoip
            && let Some(arr) = res["hosts"].as_array()
        {
            let ips: Vec<&str> = arr.iter().filter_map(|r| r["name"].as_str()).collect();
            let resolved = geoip.resolve_many(ips);
            if !resolved.is_empty() {
                res["geo"] = json!(resolved);
            }
        }
        Ok(res)
    }) {
        Ok(result) => (result, Value::Null),
        Err(e) => (Value::Null, json!(e.to_string())),
    };
    format!("window.queryResult({id},{result},{error})")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn csv_formula_and_quotes_are_escaped() {
        assert_eq!(cell(" @test"), "\"' @test\"");
        assert_eq!(cell("=1+1"), "\"'=1+1\"");
        assert_eq!(cell("a,\"b\""), "\"a,\"\"b\"\"\"");
    }
}
