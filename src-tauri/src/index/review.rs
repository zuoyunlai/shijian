use super::*;

impl Index {
    /// Remembers that `rel` was opened from the daily review, so it is not
    /// offered again as a dormant note.
    pub fn mark_review_opened(&self, rel: &str, at: &str) {
        if let Err(err) = self.conn.execute(
            "INSERT OR REPLACE INTO review_opened(path, opened_at) VALUES (?1, ?2)",
            params![rel, at],
        ) {
            eprintln!("回顾打开记录写入失败: {err}");
        }
    }

    /// Pushes one note out of the dormant list until `until` (UTC instant).
    pub fn snooze_review(&self, rel: &str, until: &str) {
        if let Err(err) = self.conn.execute(
            "INSERT OR REPLACE INTO review_snoozed(path, until) VALUES (?1, ?2)",
            params![rel, until],
        ) {
            eprintln!("回顾延后记录写入失败: {err}");
        }
    }

    /// Notes created in `[from, to)`.
    pub fn count_created_between(&self, from: &str, to: &str) -> usize {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM notes WHERE created >= ?1 AND created < ?2",
                params![from, to],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize
    }

    /// Category distribution of notes created in `[from, to)`, largest first.
    pub fn category_counts_created_between(&self, from: &str, to: &str) -> Vec<(String, usize)> {
        let result = (|| -> rusqlite::Result<Vec<(String, usize)>> {
            let mut stmt = self.conn.prepare(
                "SELECT category, COUNT(*) FROM notes \
                 WHERE created >= ?1 AND created < ?2 \
                 GROUP BY category ORDER BY COUNT(*) DESC, category ASC",
            )?;
            let rows = stmt.query_map(params![from, to], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
            })?;
            Ok(rows.filter_map(Result::ok).collect())
        })();
        result.unwrap_or_else(|err| {
            eprintln!("索引读取失败（分类统计）: {err}");
            Vec::new()
        })
    }

    /// Where notes created in `[from, to)` came from, largest first. The label
    /// is the source app when present, otherwise the URL host, otherwise empty
    /// (the frontend renders empty as "created directly").
    pub fn source_counts_created_between(&self, from: &str, to: &str) -> Vec<(String, usize)> {
        let result = (|| -> rusqlite::Result<Vec<(String, usize)>> {
            let mut stmt = self.conn.prepare(
                "SELECT source_app, source_url FROM notes \
                 WHERE created >= ?1 AND created < ?2",
            )?;
            let rows = stmt.query_map(params![from, to], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                ))
            })?;
            let mut counts: std::collections::HashMap<String, usize> =
                std::collections::HashMap::new();
            for row in rows {
                let (app, url) = row?;
                let label = source_label(app.as_deref(), url.as_deref());
                *counts.entry(label).or_insert(0) += 1;
            }
            let mut list: Vec<(String, usize)> = counts.into_iter().collect();
            list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            Ok(list)
        })();
        result.unwrap_or_else(|err| {
            eprintln!("索引读取失败（来源统计）: {err}");
            Vec::new()
        })
    }

    /// Tasks ticked (unchecked → checked) in `[from, to)`.
    pub fn count_todo_completions_between(&self, from: &str, to: &str) -> usize {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM todo_completions \
                 WHERE completed_at >= ?1 AND completed_at < ?2",
                params![from, to],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize
    }

    /// Dormant notes opened from the review in `[from, to)`.
    pub fn count_review_opened_between(&self, from: &str, to: &str) -> usize {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM review_opened \
                 WHERE opened_at >= ?1 AND opened_at < ?2",
                params![from, to],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize
    }

    /// Records that `count` tasks in `rel` were completed at `at`. Only the
    /// path and instant are stored — never task text — so encrypted notes do
    /// not leak content into the local index.
    pub fn record_todo_completions(&self, rel: &str, count: usize, at: &str) {
        if count == 0 {
            return;
        }
        let result = (|| -> rusqlite::Result<()> {
            let tx = self.conn.unchecked_transaction()?;
            for _ in 0..count {
                tx.execute(
                    "INSERT INTO todo_completions(path, completed_at) VALUES (?1, ?2)",
                    params![rel, at],
                )?;
            }
            tx.commit()
        })();
        if let Err(err) = result {
            eprintln!("待办完成记录写入失败: {err}");
        }
    }

    /// Upserts one local day's review counts and drops entries older than
    /// `keep_from` (`YYYY-MM-DD`), keeping the history table bounded.
    pub fn upsert_review_history(
        &self,
        day: &str,
        generated_at: &str,
        captured: usize,
        todos: usize,
        older: usize,
        keep_from: &str,
    ) {
        let result = (|| -> rusqlite::Result<()> {
            self.conn.execute(
                "INSERT OR REPLACE INTO review_history(day, generated_at, captured, todos, older) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    day,
                    generated_at,
                    captured as i64,
                    todos as i64,
                    older as i64
                ],
            )?;
            self.conn.execute(
                "DELETE FROM review_history WHERE day < ?1",
                params![keep_from],
            )?;
            Ok(())
        })();
        if let Err(err) = result {
            eprintln!("回顾历史写入失败: {err}");
        }
    }

    /// Local review history between two `YYYY-MM-DD` day keys, newest first.
    pub fn review_history_between(
        &self,
        from_day: &str,
        to_day: &str,
        limit: usize,
    ) -> Vec<(String, usize, usize)> {
        let result = (|| -> rusqlite::Result<Vec<(String, usize, usize)>> {
            let mut stmt = self.conn.prepare(
                "SELECT day, captured, todos FROM review_history \
                 WHERE day >= ?1 AND day <= ?2 ORDER BY day DESC LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![from_day, to_day, limit as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)? as usize,
                    row.get::<_, i64>(2)? as usize,
                ))
            })?;
            Ok(rows.filter_map(Result::ok).collect())
        })();
        result.unwrap_or_else(|err| {
            eprintln!("索引读取失败（回顾历史）: {err}");
            Vec::new()
        })
    }
}
