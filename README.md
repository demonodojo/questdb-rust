# questdb-rust

Reescritura en curso del motor QuestDB OSS 10.1.0 en Rust. El estado real está en `docs/progress.md`. Hoy lee tablas nativas `PARTITION BY NONE` y `PARTITION BY DAY` y responde un `SELECT` pequeño con `WHERE`, `GROUP BY` de una columna, `ORDER BY`, `LIMIT`, `JOIN`, `LEFT JOIN`, `RIGHT JOIN`, `FULL JOIN`, `CROSS JOIN`, `AS`, `count()`, `min()`, `max()`, `sum()`, `avg()`, `first()`, `last()`, `count_distinct()`, `concat()`, `||`, `length()`, `lower()`, `upper()`, `left()`, `right()`, `substring()`, `trim()`, `ltrim()`, `rtrim()`, `replace()`, `starts_with()`, `strpos()`, `position()`, `split_part()`, `to_lowercase()`, `to_uppercase()`, `lpad()`, `rpad()`, `quote_ident()`, `length_bytes()`, `size_pretty()`, `abs()`, `round()`, `floor()`, `ceil()`, `ceiling()`, `sign()`, `sqrt()`, `power()`, `ln()`, `log()`, `exp()`, `pi()`, `greatest()`, `least()`, `round_down()`, `round_up()`, `round_half_even()`, `coalesce()`, `nullif()`, `cast()`, `dateadd()`, `datediff()`, `year()`, `month()`, `day()`, `hour()`, `minute()`, `second()`, `millis()`, `micros()`, `nanos()`, `to_utc()`, `to_timezone()`, `to_pg_date()`, `current_schema()`, `current_database()`, `current_user()`, `session_user()`, `current_catalog()`, `version()`, `pg_is_in_recovery()`, `format_type()`, `regexp_replace()`, `current_setting()`, `pg_get_partkeydef()`, `pg_get_expr()`, `netmask()`, `geo_distance_meters()`, `geo_within_radius_latlon()`, `within_radius()`, `within_box()`, `make_geohash()`, `to_uuid()`, `json_extract()`, `to_char()`, `pg_catalog.version()`, `pg_catalog.pg_get_userbyid()`, `pg_catalog.pg_table_is_visible()`, `pg_catalog.age()`, `pg_catalog.current_schema()`, `pg_catalog.current_database()`, `pg_catalog.pg_is_in_recovery()`, `pg_catalog.pg_get_partkeydef()`, `pg_catalog.pg_get_expr()`, `long_sequence()`, `generate_series()`, `day_of_week()`, `week_of_year()`, `date_trunc()`, `timestamp_floor()`, `timestamp_ceil()`, `is_leap_year()`, `days_in_month()`, `to_str()`, `is_end_of_month()`, `day_of_week_sunday_first()` y `to_timestamp()` de un texto numérico o con un patrón, `extract()`, `to_date()`, `md5()`, `sha1()` y `sha256()`, `sin()`, `cos()`, `tan()`, `asin()`, `acos()`, `atan()`, `atan2()`, `degrees()`, `radians()`, `cot()`, `typeof()`, `not()`, `stddev()`, `variance()`, `var_pop()`, `stddev_pop()`, `ksum()`, `nsum()`, `approx_count_distinct()`, `string_agg()`, `covar_pop()`, `covar_samp()`, `corr()`, `regr_slope()`, `regr_intercept()`, `regr_r2()`, `stddev_samp()`, `var_samp()`, `bool_and()`, `bool_or()`, `first_not_null()`, `last_not_null()`, `bit_and()`, `bit_or()`, `bit_xor()`, `geomean()`, `skewness()`, `mode()`, `approx_median()`, `approx_percentile()`, `arg_max()`, `arg_min()`, `string_distinct_agg()`, `kurtosis_pop()`, `kurtosis_samp()`, `kurtosis()`, `skewness_pop()`, `vwap()`, `twap()`, `sparkline()`, `weighted_avg()`, `weighted_stddev()`, `weighted_stddev_rel()`, `weighted_stddev_freq()`, `isOrdered()`, `percentile_disc()`, `percentile_cont()`, `skewness_samp()`, `quantile_cont()`, `quantile_disc()`, `glob()`, `ilike()`, `like()`, `switch()`, `bar()`, `haversine_dist_deg()`, `timestamp_sequence()`, `mid()`, `spread()`, `spread_bps()`, `wmid()`, `between()`, `in`, `=`, `<>`, `<`, `>`, `>=`, `<=`, `+`, `-`, `*`, `/`, `%`, `-value`, `~value`, `and`, `or`, `||`, `IS NULL`, `IS NOT NULL`, `BETWEEN`, `NOT BETWEEN`, `LIKE`, `NOT LIKE`, `ILIKE`, `NOT ILIKE`, `~`, `!~`, `&`, `|`, `^`, `=`, `<>`, `!=`, `<`, `>`, `>=`, `<=`, `::string`, `::long`, `::int`, `::double`, `::float`, `::boolean`, `::byte`, `::short`, `::char`, `::symbol`, `::varchar`, `::date`, `::timestamp`. No es un sustituto de QuestDB.

## Probar el slice

```bash
tools/check.sh
cargo run -p qdb-server --bin qdb -- query \
  --data-dir tests/fixtures/h1 \
  --sql "SELECT id, note FROM sensors WHERE id > 1"
```

La tabla `sensors` la escribió el binario QuestDB 10.1.0 (`e11c837f8a169b533540bd6fa57ef3d520b68ad9`). El SQL está en `tests/fixtures/h1/load.sql`.

## Servidor HTTP y PostgreSQL Wire

Arranca el servidor en `127.0.0.1:9000` con una raíz de datos que contenga las tablas:

```bash
cargo run -p qdb-server --bin qdb -- serve --data-dir tests/fixtures/h1
curl http://127.0.0.1:9000/health
curl --get --data-urlencode 'query=SELECT id FROM sensors WHERE id > 1' \
  http://127.0.0.1:9000/exec
```

El servidor atiende `/health` y consultas `GET /exec` en modo de solo lectura. Para habilitar consultas SQL por PostgreSQL Wire, pasa `--pg-bind 127.0.0.1:8812` (`psql` funciona sin TLS ni autenticación). El protocolo simple-query y extended-query Parse/Bind/Describe/Execute/Sync están implementados, con parámetros textuales y los formatos binarios básicos, suspensión/reanudación de portals y recuperación tras error al recibir Sync. El CRUD transaccional comprobado para los ejemplos Seawater crea tablas `PARTITION BY NONE` nativas, inserta una o varias filas parametrizadas, soporta UPDATE/DELETE multi-fila (incluido `DELETE FROM tabla`), `RETURNING`, `DROP TABLE`, defaults escalares, NOT NULL, PK/UNIQUE/FK individuales, `ON DELETE/UPDATE CASCADE`, `ALTER TABLE ... DROP CONSTRAINT` y las consultas JSON concretas de `Query.all`, `pluck`, `with_many`, `with_one` y `Model` create/update/find/delete. `BEGIN`/`COMMIT`/`ROLLBACK` funcionan por conexión mediante staging y publicación recuperable de directorios nativos; la transacción copia la raíz `db`. No equivale a paridad completa con PostgreSQL/Seawater: faltan secuencias completas, restricciones compuestas y otras acciones FK, operaciones de esquema restantes, catálogo PostgreSQL general y JSONB/subconsultas arbitrarias. Para activar ILP/TCP, pasa `--ilp-bind 127.0.0.1:9009`. ILP requiere una tabla ya creada, timestamp explícito en nanosegundos y columnas fijas, STRING o VARCHAR compatibles; admite tags SYMBOL nuevos y escapes en measurement, nombres, tags y campos de texto. PostgreSQL Wire aún no implementa autenticación, TLS, todos los OID/formats ni paridad completa de errores.

Las fixtures de escritura permiten probar ILP sin tocar las fixtures de lectura:

```bash
mkdir -p target/qdb-data
cp -a tests/fixtures/h1_write/db target/qdb-data/
cargo run -p qdb-server --bin qdb -- serve \
  --data-dir target/qdb-data --ilp-bind 127.0.0.1:9009 --pg-bind 127.0.0.1:8812
```

Envía un campo simple o un tag de símbolo ya existente, terminado en salto de línea, a `127.0.0.1:9009`:

```bash
printf 'append_probe value=30i 1577836802000000000\n' | nc 127.0.0.1 9009
printf 'tag_probe,site=north value=30i 1577836802000000000\n' | nc 127.0.0.1 9009
```

El servidor cierra cada conexión HTTP tras una solicitud y rechaza cabeceras truncadas (400) o mayores de 16 KiB (431).

## Docker

```bash
docker build -t qdb-rust .
docker run --rm -p 9000:9000 \
  -v "$PWD/tests/fixtures/h1:/var/lib/qdb:ro" qdb-rust
curl http://127.0.0.1:9000/health
curl --get --data-urlencode 'query=SELECT id FROM sensors WHERE id > 1' \
  http://127.0.0.1:9000/exec
```

La imagen compila en una etapa `rust:1.85-bookworm` y ejecuta el binario con usuario sin privilegios sobre `/var/lib/qdb`, que se declara como volumen. Sin datos montados y con la configuración por defecto responde `/health`; el modo CRUD puede crear tablas nativas si habilitas PostgreSQL Wire. Para habilitar PG Wire e ILP/TCP en una raíz persistente y escribible, pasa los argumentos completos del servidor:

```bash
docker run --rm -p 9000:9000 -p 8812:8812 -p 9009:9009 \
  -v qdb-data:/var/lib/qdb qdb-rust \
  serve --data-dir /var/lib/qdb --http-bind 0.0.0.0:9000 \
  --pg-bind 0.0.0.0:8812 --ilp-bind 0.0.0.0:9009
```

Rust estable con `rustfmt` y `clippy`. No hace falta Java para los tests del port. Java 25 y el tarball `questdb-10.1.0-no-jre-bin` solo hacen falta para regenerar el fixture (`tools/generate_fixtures.sh`) o levantar el oráculo (`tools/run_reference.sh`).

Proyecto no oficial, no afiliado ni respaldado por QuestDB. Licencia Apache-2.0. Ver `LICENSE.txt`, `NOTICE` y `docs/LICENSING.md`.
