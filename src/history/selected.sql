-- Disjoint source buckets for the chart, coverage, adapter list and Top N.
-- ?1 = display step, ?2 and ?3 = inclusive local dates, ?4 and ?5 = UTC
-- seconds [start,end) rounded inwards. Only inspect finer data at the edges.
WITH selected AS MATERIALIZED (
    SELECT * FROM coverage
    WHERE step=?1 AND day BETWEEN ?2 AND ?3 AND at>=?4 AND at<=?5-step
    UNION ALL
    SELECT * FROM coverage
    WHERE ?1=86400 AND step=3600 AND day IN (?2,?3) AND ?2<=?3
      AND day>=(SELECT hour_day FROM state)
      AND at>=?4 AND at<=?5-step
      AND (day-off<?4 OR day-off+86400>?5)
    UNION ALL
    SELECT * FROM coverage
    WHERE ?1>60 AND step=60 AND day IN (?2,?3) AND ?2<=?3
      AND day>=(SELECT min_day FROM state)
      AND at>=?4 AND at<=?5-step
      AND (at-(at+off)%3600<?4 OR at-(at+off)%3600+3600>?5)
)
