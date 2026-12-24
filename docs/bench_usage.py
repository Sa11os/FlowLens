"""Size synthetic FlowLens rollups and time warm Top 10 queries. Run with Python 3.10+."""

import math
import random
import sqlite3
import sys
import tempfile
from collections import Counter
from contextlib import closing
from pathlib import Path
from statistics import median
from time import perf_counter_ns

DAY = 86_400
END = 1_767_225_600  # 2026-01-01 00:00 UTC, exclusive
ROUNDS = 30


def day_profile(rng):
    # Rotate 20 active apps per minute through 50 per hour and 100 per day.
    minutes = []
    for minute in range(1440):
        for i in range(20):
            app = (minute // 60 * 7 + (minute * 11 + i) % 50) % 100
            rx = int(2 ** rng.uniform(10, 23))
            tx = int(2 ** rng.uniform(8, 20))
            minutes.append((minute * 60, app, rx, tx))
    return sorted(minutes)


def rollup(rows, step):
    rx, tx = Counter(), Counter()
    for t, app, down, up in rows:
        key = (t // step * step, app)
        rx[key] += down
        tx[key] += up
    return [(t, a, rx[t, a], tx[t, a]) for t, a in sorted(rx)]


def populate(db, table, days, profiles, expected):
    db.execute(f"""CREATE TABLE {table} (
        t INTEGER NOT NULL, app INTEGER NOT NULL, rx INTEGER NOT NULL, tx INTEGER NOT NULL,
        PRIMARY KEY(t, app)) STRICT, WITHOUT ROWID""")
    db.execute(f"CREATE INDEX {table}_app ON {table}(app, t)")
    # Repeat a synthetic week. Overlapping tiers have identical byte totals.
    rows = ((END - d * DAY + t, a, rx, tx) for d in range(days, 0, -1)
            for t, a, rx, tx in profiles[d % len(profiles)])
    with db:
        db.executemany(f"INSERT INTO {table} VALUES (?, ?, ?, ?)", rows)
    count = db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]
    assert count == expected
    print(f"{table}: {count:,} rows")


def benchmark(db, table, days):
    sql = f"""SELECT app, SUM(rx + tx) AS total FROM {table}
              WHERE t >= ? AND t < ? GROUP BY app ORDER BY total DESC, app LIMIT 10"""
    bounds = (END - days * DAY, END)
    for _ in range(3):
        db.execute(sql, bounds).fetchall()
    times = []
    for _ in range(ROUNDS):
        start = perf_counter_ns()
        result = db.execute(sql, bounds).fetchall()
        times.append((perf_counter_ns() - start) / 1e6)
    p95 = sorted(times)[math.ceil(ROUNDS * 0.95) - 1]
    print(f"{table} {days}d Top 10: median {median(times):.2f} ms, p95 {p95:.2f} ms")
    return result


def main():
    print(f"Python {sys.version.split()[0]}, SQLite {sqlite3.sqlite_version}, "
          f"3 warmups + {ROUNDS} runs, nearest-rank p95")
    rng = random.Random(42)
    minutes = [day_profile(rng) for _ in range(7)]
    hours = [rollup(day, 3600) for day in minutes]
    days = [rollup(day, DAY) for day in hours]
    with tempfile.TemporaryDirectory(prefix="flowlens-bench-") as tmp:
        path = Path(tmp) / "synthetic.db"
        with closing(sqlite3.connect(path)) as db:
            mode = db.execute("PRAGMA journal_mode=WAL").fetchone()[0]
            assert mode == "wal"
            db.execute("PRAGMA synchronous=NORMAL")
            populate(db, "app_minute", 30, minutes, 864_000)
            populate(db, "app_hour", 365, hours, 438_000)
            populate(db, "app_day", 1095, days, 109_500)
            checkpoint = db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone()
            assert checkpoint == (0, 0, 0)
            size = path.stat().st_size
            print(f"DB incl. indexes after checkpoint: {size:,} bytes ({size / 2**20:.2f} MiB)")
            benchmark(db, "app_minute", 1)
            hourly = benchmark(db, "app_hour", 30)
            benchmark(db, "app_day", 365)
            raw = benchmark(db, "app_minute", 30)
            assert hourly == raw
            print("30d Top 10 matches across minute and hourly tables")


if __name__ == "__main__":
    main()
