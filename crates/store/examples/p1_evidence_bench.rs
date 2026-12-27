//! P1 N2 证据清理基准：同一二进制内对同一批 500 个命名空间、5000 条到期证据，
//! 交替比较“P0 逐命名空间单条 DELETE 循环”与“P1 `purge_expired_evidence_batch` 每批 100 个”。
//! SQL 次数由 PostgreSQL `pg_stat_statements` 实测统计。

use std::time::Instant;

use chrono::Utc;
use mem_core::EvidenceStore;
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row};
use store::PostgresHubStore;

fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[s.len() / 2]
}

async fn seed_expired(pool: &PgPool, names: &[String], now: chrono::DateTime<Utc>) {
    sqlx::query(
        r#"
        insert into memory_evidence (id, namespace, source_kind, content_hash, excerpt, expires_at)
        select gen_random_uuid(), u, 'session', 'bench-hash', 'expired bench row', $2
        from unnest($1::text[]) as t(u), generate_series(1, 10)
        "#,
    )
    .bind(names)
    .bind(now - chrono::Duration::hours(1))
    .execute(pool)
    .await
    .unwrap();
}

async fn delete_count(m: &PgPool) -> i64 {
    let row = sqlx::query(
        r#"
        select coalesce(sum(calls),0)::bigint as n from pg_stat_statements
        where ltrim(lower(query)) like 'delete from memory_evidence%'
          and query not ilike '%pg_stat_statements%'
        "#,
    )
    .fetch_one(m)
    .await
    .unwrap();
    row.get::<i64, _>("n")
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL required");
    let out_path =
        std::env::var("P1_EV_BENCH_OUT").unwrap_or_else(|_| "p1_ev_bench.json".to_string());
    let m = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    sqlx::query("create extension if not exists pg_stat_statements")
        .execute(&m)
        .await
        .unwrap();
    let store = PostgresHubStore::connect(&url, 16, 30_000).await.unwrap();
    let pool = store.pool();

    sqlx::query(
        "insert into agents (agent_id, name, owner_account_id) values ('p1ev-bench-owner', 'p1ev-bench-owner', '00000000-0000-0000-0000-000000000001') on conflict (agent_id) do nothing",
    )
    .execute(&pool)
    .await
    .unwrap();

    let now = Utc::now();
    let mut loop_lat = Vec::new();
    let mut batch_lat = Vec::new();
    let mut loop_sql = Vec::new();
    let mut batch_sql = Vec::new();

    for round in 0..5 {
        let names: Vec<String> = (0..500)
            .map(|i| format!("p1ev_{}_{}_{}", now.timestamp_millis(), round, i))
            .collect();
        sqlx::query(
            "insert into namespaces (namespace, owner_agent) select u, 'p1ev-bench-owner' from unnest($1::text[]) as t(u)",
        )
        .bind(&names)
        .execute(&pool)
        .await
        .unwrap();
        // 永久保留对照行（每命名空间 1 条，expires_at IS NULL）
        sqlx::query(
            "insert into memory_evidence (id, namespace, source_kind, content_hash, excerpt, expires_at) select gen_random_uuid(), u, 'session', 'perm', 'keep', null from unnest($1::text[]) as t(u)",
        )
        .bind(&names)
        .execute(&pool)
        .await
        .unwrap();

        // 交错顺序：偶数轮先 loop 后 batch，奇数轮先 batch 后 loop。
        let order = if round % 2 == 0 { [0, 1] } else { [1, 0] };
        for which in order {
            seed_expired(&pool, &names, now).await;
            sqlx::query("select pg_stat_statements_reset()")
                .execute(&m)
                .await
                .unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            let t0 = Instant::now();
            if which == 0 {
                // P0 算法：逐命名空间单条 DELETE（与修复前 postgres/working.rs 相同 SQL）
                let mut deleted = 0usize;
                for ns in &names {
                    let res = sqlx::query(
                        "delete from memory_evidence where namespace = $1 and expires_at is not null and expires_at <= $2",
                    )
                    .bind(ns)
                    .bind(now)
                    .execute(&pool)
                    .await
                    .unwrap();
                    deleted += res.rows_affected() as usize;
                }
                assert_eq!(deleted, 5000);
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                let calls = delete_count(&m).await;
                loop_lat.push(ms);
                loop_sql.push(calls as f64);
            } else {
                // P1 算法：生产批量方法（namespace = any($1) 每批 100 个）
                let purged = store
                    .purge_expired_evidence_batch(&names, now)
                    .await
                    .unwrap();
                assert_eq!(purged, 5000);
                let ms = t0.elapsed().as_secs_f64() * 1000.0;
                let calls = delete_count(&m).await;
                batch_lat.push(ms);
                batch_sql.push(calls as f64);
            }
            let left_perm: i64 = sqlx::query_scalar(
                "select count(*) from memory_evidence where namespace = any($1::text[])",
            )
            .bind(&names)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(left_perm, 500, "永久保留证据必须全部保留");
        }
        sqlx::query("delete from memory_evidence where namespace = any($1::text[])")
            .bind(&names)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("delete from namespaces where namespace = any($1::text[])")
            .bind(&names)
            .execute(&pool)
            .await
            .unwrap();
    }

    let result = serde_json::json!({
        "namespaces": 500,
        "expired_rows_per_run": 5000,
        "rounds": 5,
        "per_namespace_loop": { "p50_ms": median(&loop_lat), "samples_ms": loop_lat, "delete_sql_calls": loop_sql },
        "batch_any_100": { "p50_ms": median(&batch_lat), "samples_ms": batch_lat, "delete_sql_calls": batch_sql },
    });
    std::fs::write(
        &out_path,
        serde_json::to_string_pretty(&result).unwrap() + "\n",
    )
    .unwrap();
    println!(
        "P1_EV_BENCH {out_path}\n{}",
        serde_json::to_string_pretty(&result).unwrap()
    );
}
