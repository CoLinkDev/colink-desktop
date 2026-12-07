use std::io::Write;
use rusqlite::{params_from_iter, types::Value, Row};
use super::Database;
use crate::{developer::{TrafficEvent, TrafficFilter}, error::AppResult};

pub(super) const IS_ERROR: &str = "(status != 'ok' AND NOT (length(status) = 3 AND status GLOB '2[0-9][0-9]'))";
const FEATURE: &str = "CASE
 WHEN instr(kind, '.v') > 0 THEN substr(kind, 1, instr(kind, '.v') - 1)
 WHEN instr(kind, '/transfer/') > 0 THEN 'file'
 WHEN instr(kind, '/camera/') > 0 THEN 'camera'
 WHEN instr(kind, '/api/v1/note') > 0 THEN 'notes'
 WHEN instr(kind, '/api/v1/auth') > 0 THEN 'auth'
 WHEN instr(kind, '/api/v1/device') > 0 THEN 'devices'
 WHEN instr(kind, '/api/v1/update') > 0 THEN 'update'
 WHEN category = 'tunnel' THEN 'tunnel'
 ELSE 'other' END";
const COLUMNS: &str = "id, created_at, direction, category, peer_device_id, peer_name, route, kind,
 size_bytes, status, duration_ms, attempt, correlation_id, session_id, detail, body";

fn predicate(filter: &TrafficFilter) -> (String, Vec<Value>) {
    let mut clauses = vec!["1 = 1".to_string()];
    let mut values = Vec::new();
    for (column, value) in [("category", &filter.category), ("direction", &filter.direction), ("peer_device_id", &filter.peer_device_id)] {
        if let Some(value) = value {
            clauses.push(format!("{column} = ?"));
            values.push(Value::Text(value.clone()));
        }
    }
    if let Some(feature) = &filter.feature {
        clauses.push(format!("({FEATURE}) = ?"));
        values.push(Value::Text(feature.clone()));
    }
    if filter.errors_only { clauses.push(IS_ERROR.into()); }
    if !filter.search.is_empty() {
        clauses.push("(instr(lower(kind), lower(?)) > 0 OR instr(lower(detail), lower(?)) > 0)".into());
        values.extend([Value::Text(filter.search.clone()), Value::Text(filter.search.clone())]);
    }
    if let Some(after) = filter.after_id { clauses.push("id > ?".into()); values.push(Value::Integer(after)); }
    if let Some(before) = filter.before_id { clauses.push("id < ?".into()); values.push(Value::Integer(before)); }
    (clauses.join(" AND "), values)
}

fn event(row: &Row<'_>) -> rusqlite::Result<TrafficEvent> {
    Ok(TrafficEvent {
        id: Some(row.get(0)?), created_at: row.get(1)?, direction: row.get(2)?,
        category: row.get(3)?, peer_device_id: row.get(4)?, peer_name: row.get(5)?,
        route: row.get(6)?, kind: row.get(7)?, size_bytes: row.get(8)?,
        status: row.get(9)?, duration_ms: row.get(10)?, attempt: row.get(11)?,
        correlation_id: row.get(12)?, session_id: row.get(13)?, detail: row.get(14)?,
        body: row.get(15)?, is_error: row.get(16)?, feature: row.get(17)?,
    })
}

impl Database {
    pub fn query_traffic_events(&self, filter: &TrafficFilter, limit: usize) -> AppResult<Vec<TrafficEvent>> {
        let connection = self.open()?;
        let (predicate, mut values) = predicate(filter);
        let order = if filter.after_id.is_some() { "ASC" } else { "DESC" };
        values.push(Value::Integer(limit.min(2000) as i64));
        let mut statement = connection.prepare(&format!("SELECT {COLUMNS}, {IS_ERROR}, {FEATURE} FROM traffic_events WHERE {predicate} ORDER BY id {order} LIMIT ?"))?;
        let rows = statement.query_map(params_from_iter(values), event)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn count_filtered_traffic(&self, filter: &TrafficFilter) -> AppResult<i64> {
        let (predicate, values) = predicate(filter);
        self.open()?.query_row(&format!("SELECT COUNT(*) FROM traffic_events WHERE {predicate}"), params_from_iter(values), |row| row.get(0)).map_err(Into::into)
    }

    pub fn export_filtered_traffic(&self, filter: &TrafficFilter, writer: &mut impl Write) -> AppResult<()> {
        let connection = self.open()?;
        let (predicate, values) = predicate(filter);
        let mut statement = connection.prepare(&format!("SELECT {COLUMNS}, {IS_ERROR}, {FEATURE} FROM traffic_events WHERE {predicate} ORDER BY id ASC"))?;
        for row in statement.query_map(params_from_iter(values), event)? {
            serde_json::to_writer(&mut *writer, &row?)?;
            writer.write_all(b"\n")?;
        }
        writer.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_page_and_export_all_matching_rows_with_one_error_definition() {
        let root = tempfile::tempdir().unwrap();
        let db = Database::new(root.path().join("traffic.db"));
        db.initialize().unwrap();
        for (kind, category, status, direction, peer) in [
            ("file.v4.offer", "lan", "ok", "out", "phone"),
            ("GET /api/v1/notes", "server", "299", "out", ""),
            ("file.v4.route", "cloud", "aborted", "out", "phone"),
            ("message.v1.text", "lan", "failed", "in", "tablet"),
            ("GET /transfer/v4/session", "data", "206", "in", "phone"),
            ("file.v4.result", "cloud", "503", "out", "phone"),
            ("GET /api/v1/devices", "server", "200oops", "out", ""),
        ] {
            db.insert_traffic_events(&[TrafficEvent { kind: kind.into(), category: category.into(), status: status.into(), direction: direction.into(), peer_device_id: Some(peer.into()), detail: "{\"redacted\":true}".into(), ..Default::default() }]).unwrap();
        }
        let filter = TrafficFilter { category: Some("cloud".into()), feature: Some("file".into()), direction: Some("out".into()), peer_device_id: Some("phone".into()), errors_only: true, search: "REDACTED".into(), ..Default::default() };
        assert_eq!(db.count_filtered_traffic(&filter).unwrap(), 2);
        let rows = db.query_traffic_events(&filter, 1).unwrap();
        assert_eq!(rows[0].kind, "file.v4.result");
        assert!(rows[0].is_error);
        let older = db.query_traffic_events(&TrafficFilter { before_id: rows[0].id, ..filter.clone() }, 10).unwrap();
        assert_eq!(older.len(), 1);
        assert_eq!(older[0].status, "aborted");
        assert!(older[0].is_error);
        let newer = db.query_traffic_events(&TrafficFilter { after_id: older[0].id, ..filter.clone() }, 10).unwrap();
        assert_eq!(newer[0].id, rows[0].id);
        let mut exported = Vec::new();
        db.export_filtered_traffic(&filter, &mut exported).unwrap();
        assert_eq!(String::from_utf8(exported).unwrap().lines().count(), 2);
        let all = db.query_traffic_events(&TrafficFilter::default(), 50).unwrap();
        assert_eq!(all.iter().filter(|r| r.is_error).count(), 4);
        assert_eq!(all.iter().find(|r| r.status == "299").unwrap().feature, "notes");
    }
}
