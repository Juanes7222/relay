\set ON_ERROR_STOP on
-- Compare disposable fixtures or a small, quiescent database.
SELECT format(
    'SELECT %L, count(*), encode(sha256(convert_to(coalesce(string_agg(row_hash, %L ORDER BY row_hash), %L), %L)), %L)
     FROM (SELECT encode(sha256(convert_to(to_jsonb(data)::text, %L)), %L) AS row_hash FROM %I.%I AS data) AS rows',
    schemaname || '.' || tablename, '', '', 'UTF8', 'hex', 'UTF8', 'hex', schemaname, tablename
)
FROM pg_tables
WHERE schemaname = 'relay' OR (schemaname = 'public' AND tablename = '_sqlx_migrations')
ORDER BY schemaname, tablename
\gexec
