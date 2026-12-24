CREATE TABLE watermarks(
    instance TEXT PRIMARY KEY, seq INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE state(
    id INTEGER PRIMARY KEY CHECK(id=1), last_at INTEGER NOT NULL,
    min_day INTEGER NOT NULL, hour_day INTEGER NOT NULL, daily_day INTEGER NOT NULL,
    event_day INTEGER NOT NULL
) STRICT;
INSERT INTO state VALUES(1,0,0,0,0,0);

CREATE TABLE cleared(
    first INTEGER NOT NULL, last INTEGER NOT NULL, PRIMARY KEY(first,last)
) STRICT, WITHOUT ROWID;

-- Names and adapter identifiers live once in the dictionary.
CREATE TABLE names(
    id INTEGER PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, folded TEXT NOT NULL,
    UNIQUE(kind,folded)
) STRICT;

-- Device counters and network/ETW coverage share one row per time bucket.
CREATE TABLE coverage(
    step INTEGER NOT NULL, day INTEGER NOT NULL, at INTEGER NOT NULL, off INTEGER NOT NULL,
    rx INTEGER NOT NULL, tx INTEGER NOT NULL, covered_ms INTEGER NOT NULL,
    app_ms INTEGER NOT NULL, lost INTEGER NOT NULL, first_ms INTEGER NOT NULL,
    PRIMARY KEY(step,day,at,off)
) STRICT, WITHOUT ROWID;

CREATE TABLE counters(
    step INTEGER NOT NULL, day INTEGER NOT NULL, at INTEGER NOT NULL, off INTEGER NOT NULL,
    dim INTEGER NOT NULL REFERENCES names(id), rx INTEGER NOT NULL, tx INTEGER NOT NULL,
    PRIMARY KEY(step,day,at,off,dim)
) STRICT, WITHOUT ROWID;
CREATE INDEX by_dimension ON counters(dim,step,day);

CREATE TABLE events(
    id INTEGER PRIMARY KEY, at INTEGER NOT NULL, day INTEGER NOT NULL, minute INTEGER NOT NULL,
    title TEXT NOT NULL, detail TEXT NOT NULL, warn INTEGER NOT NULL, repeats INTEGER NOT NULL,
    UNIQUE(minute,title,detail,warn)
) STRICT;
CREATE INDEX by_event_time ON events(at);
CREATE INDEX by_event_day ON events(day,at);
