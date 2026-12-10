//! A deliberately small SQL surface for the H1 read slice.
//!
//! Accepted form:
//! `SELECT <cols>|*|<aggregate>|<col>, <aggregate> FROM <table> [WHERE <col> <op> <literal>] [GROUP BY <col>] [ORDER BY <col>|<aggregate> [ASC|DESC] [, ...]] [LIMIT n | LIMIT lo, hi]`
//!
//! An aggregate is `count()`, `count(<col>)`, `min(<col>)`, `max(<col>)`, `sum(<col>)`, `avg(<col>)`, `first(<col>)`, `last(<col>)` or `count_distinct(<col>)`.
//!
//! `LIMIT n` keeps the first `n` rows after `WHERE` and `ORDER BY`. A negative
//! `n` keeps the last `|n|` rows in that same order. `LIMIT lo, hi` keeps the
//! half-open interval, with negative bounds counted from the end. A negative
//! lower bound and a positive upper bound are rejected when there is no
//! `ORDER BY`, or when the only key is the designated timestamp. Any other
//! key list keeps the last `|lo|` rows. Equal keys keep their incoming order.
//! `count()` counts filtered rows. `count(col)` skips nulls, and also a `CHAR`
//! whose stored value is 0. `count` of a `BOOLEAN` is rejected. `min` and `max`
//! skip those same values and return NULL when every value was skipped. A
//! `BOOLEAN` argument becomes `0.0` or `1.0`. `-0.0` and `0.0` tie, and the
//! value already chosen stays. `sum` skips nulls and returns NULL when every
//! value was skipped. Integers, dates, timestamps and symbol keys sum to
//! `LONG`. `FLOAT` and `DOUBLE` keep their type. `-0.0` summed with `0.0`
//! becomes `0.0`. `avg` divides that sum by the number of values and always
//! returns `DOUBLE`. A `BOOLEAN` counts as `0.0` or `1.0`. `first` and `last`
//! keep the value of the earliest and latest row in read order, including null
//! and a `CHAR` 0, and keep the column type. `count_distinct` skips nulls and a
//! `CHAR` 0, counts an empty string and a numeric zero, and treats `-0.0` as
//! different from `0.0`. With no values it returns 0. Inside `GROUP BY` it has
//! no `FLOAT`, `DOUBLE` or `BOOLEAN` overload. `concat` joins two or more
//! values into a string. A text null is empty, a numeric null is `null`, and a
//! null float is `NaN`. `||` is `concat` for two columns and names the result
//! `concat(left, right)`. `length` returns the character count as `INT`, or `-1`
//! when the text is null. `lower` returns the text in lowercase, or NULL when
//! the text is null. `upper` returns the text in uppercase, or NULL when the
//! text is null. `left` and `right` keep that many characters. A negative
//! count drops characters from the other end, and a null text or count stays
//! NULL. `substring` takes a 1-based start and a length. A constant length of 0
//! is empty, and a constant start that ends before the text is NULL. A negative
//! length is rejected. `trim` removes ASCII spaces from both ends and keeps a
//! null text null. `ltrim` and `rtrim` do the same from the left or the right.
//! `replace` substitutes non-overlapping matches. A null argument stays null,
//! and an empty search leaves the text unchanged. `starts_with` returns a
//! boolean. A null text or prefix is false, and an empty prefix matches any
//! non-null text. `glob` matches text against a constant pattern and returns a
//! boolean. A null text is false, and the pattern must not be null or empty.
//! `ilike` is a case-insensitive `LIKE`: `%` matches any text and `_` matches
//! one character. A null text or a null or empty pattern is false. `like` is
//! the case-sensitive form and names the column `text like pattern`.
//! `value LIKE pattern` is that function. `NOT LIKE` negates it and names
//! the column `not(value like pattern)`. `value ILIKE pattern` is `ilike`.
//! `NOT ILIKE` negates it and names the column `not(value ilike pattern)`.
//! `value ~ pattern` matches a constant regular expression. A null text is
//! false. `!~` negates that match and names the column `value !~ pattern`.
//! `switch`
//! picks a result whose constant case equals the key. An even argument count
//! makes the last value the else branch. An unmatched key is NULL when there
//! is no else branch. `bar` renders a value between a minimum and a maximum
//! as a block string of the requested width. A null value, a non-positive
//! width, or a minimum that is not below the maximum is NULL.
//! `haversine_dist_deg` sums the great-circle distance, in kilometres, between
//! consecutive finite points and returns `DOUBLE`. With no segment the result
//! is `0.0`. `timestamp_sequence` returns a `TIMESTAMP` that starts at its first
//! argument and advances by the second. Without `ORDER BY` the advance follows
//! the rows that `LIMIT` keeps. `mid` returns the mean of two numbers as
//! `DOUBLE`. A null argument makes the result null. `spread` returns the
//! second number minus the first, also as `DOUBLE`. `spread_bps` divides that
//! spread by the midpoint and scales it to basis points. `wmid` returns the
//! size-weighted midpoint of a bid and an ask as `DOUBLE`. `between` reports
//! whether a timestamp or an integer lies inside a closed interval and returns
//! `BOOLEAN`. `value BETWEEN low AND high` is that function and names the
//! column `value between (low, high)`. `NOT BETWEEN` negates it and names the
//! column `not(value between (low, high))`. `in` reports whether a value equals one listed constant and
//! returns `BOOLEAN`. A null value is false. `=` compares a column with one
//! constant and returns `BOOLEAN`. Null equals null, and `-0.0` equals `0`.
//! `IS NULL` is that comparison and names the column `value = NULL`.
//! `IS NOT NULL` is that comparison negated and names the column `value != NULL`.
//! `<>` and `!=` are that comparison negated. `<` reports whether the column is less than the constant. A null is not less than anything, and `-0.0` is not less than `0`. `>` reports whether the column is greater than the constant. A null is not greater than anything, and `-0.0` is not greater than `0`. `>=` reports whether the column is greater than or equal to the constant. Null is greater than or equal to null, and `-0.0` is greater than or equal to `0`. `<=` reports whether the column is less than or equal to the constant. Null is less than or equal to null, and `-0.0` is less than or equal to `0`. `+` adds a constant to a column and keeps the column's numeric type. A null makes the result null, and `-0.0 + 0` is `0.0`. Adding two columns keeps a shared numeric type. `LONG` with `INT` widens to `LONG`, and `-0.0 + -0.0` stays `-0.0`. `-` subtracts a constant from a column and keeps that type. A null makes the result null, and `-0.0 - 0` stays `-0.0`. Subtracting two columns keeps a shared numeric type. `LONG` with `INT` widens to `LONG`, and `-0.0 - -0.0` is `0.0`. `*` multiplies a column by a constant and keeps that type. A null makes the result null, and `-0.0 * 0` stays `-0.0`. Multiplying two columns keeps a shared numeric type. `LONG` with `INT` widens to `LONG`, and `-0.0 * -0.0` is `0.0`. `/` divides a column by a constant and keeps that type. A null or a zero divisor makes the result null. Integer division truncates toward zero, and `-0.0 / 2` stays `-0.0`. Dividing two columns keeps a shared numeric type. `LONG` with `INT` widens to `LONG`. Dividing by zero, including `-0.0 / -0.0`, is null. `%` returns the remainder of a column and a constant and keeps that type. A null or a zero divisor makes the result null. The sign follows the dividend, and `-0.0 % 2` stays `-0.0`. The remainder of two columns keeps a shared numeric type. `LONG` with `INT` widens to `LONG`. A zero divisor, including `-0.0 % -0.0`, is null, and the sign follows the dividend. `&` is the bitwise AND of two integer columns. A null operand is null, and `LONG` with `INT` widens to `LONG`. `|` is the bitwise OR of two integer columns with the same type rules. `^` is the bitwise XOR of two integer columns with the same type rules. `=` of two columns returns `BOOLEAN`. A null equals a null, and a null does not equal a value. `<>` of two columns returns `BOOLEAN`. A null is not distinct from a null. `<` of two columns returns `BOOLEAN`. A null is not less than a null or a value. `>` of two columns returns `BOOLEAN`. A null is not greater than a null or a value. `>=` of two columns returns `BOOLEAN`. A null is greater than or equal to a null, and a null is not greater than or equal to a value. `<=` of two columns returns `BOOLEAN`. A null is less than or equal to a null, and a null is not less than or equal to a value. `!=` of two columns returns `BOOLEAN`. A null is not distinct from a null. `column::string` casts one column to `STRING` and keeps a null null. The header keeps the written type name. `column::long` casts one column to `LONG`. Text that is not an integer becomes null. `column::int` casts one column to `INT` with the same null rule. `column::double` casts one column to `DOUBLE`. Text that is not a number becomes null, and `-0.0` stays `-0.0`. `column::float` is that same cast: the header is `column::DOUBLE`. `column::boolean` casts one column to `BOOLEAN`. Null, zero, and text become false. `column::byte` casts one column to `BYTE`. Null and text become zero. `column::short` casts one column to `SHORT` with the same zero rule. `column::char` casts one column to `CHAR`. Null and zero are empty, a positive integer is that code point, and text keeps its first character. `column::symbol` casts one column to `SYMBOL`. Null and a zero char stay null, and a number is written in decimal. `column::varchar` casts one column to `VARCHAR` with the same text rules. `column::date` casts one column to `DATE`. An integer is epoch milliseconds, and a timestamp keeps that instant to the millisecond. `column::timestamp` casts one column to `TIMESTAMP`. An integer is epoch microseconds, and a date keeps that instant in microseconds. `kurtosis_samp` returns the sample excess kurtosis as `DOUBLE`. Fewer than four finite values, or values that are all equal, leave NULL. `kurtosis` is that same sample excess kurtosis. `nanos` returns the nanoseconds inside the current microsecond as `INT`. A microsecond value has none, so a present value is `0` and null stays NULL. `to_utc` subtracts a timezone's local offset and returns `TIMESTAMP`. `UTC` leaves the instant unchanged, and a null date in `Europe/Madrid` keeps the shifted null sentinel. `to_timezone` adds that same offset. A null date in `Europe/Madrid` becomes `294247-01-10T03:46:10.775808Z`, and in `America/New_York` it becomes `294247-01-09T23:04:52.775808Z`. `to_pg_date` parses a `y-MM-dd` text into a `DATE` at midnight and returns NULL when the text does not match. `current_schema` returns the string `public` on every row. `current_database` returns the string `qdb` on every row. `current_user` returns the string `admin` on every row. `session_user` returns the same string `admin` on every row. `current_catalog` returns the string `qdb` on every row. `version` returns `PostgreSQL 12.3, compiled by Visual C++ build 1914, 64-bit, QuestDB` on every row. `pg_is_in_recovery` returns the boolean `false` on every row. `format_type` returns NULL when both arguments are accepted as integer-like or text values. `regexp_replace` replaces every literal occurrence of the pattern and returns NULL when the value, the pattern, or the replacement is NULL. `current_setting` returns an empty string for a string constant or null, and returns `123000` for `server_version_num`. `pg_get_partkeydef` returns NULL when its argument is accepted as an integer-like or text value. `pg_get_expr` returns NULL for a text value with an integer relation, and also when a third boolean argument is present. `netmask` returns the IPv4 mask of a CIDR prefix. A missing prefix is `255.255.255.255`, and prefix `0` or an invalid prefix is NULL. `geo_distance_meters` returns the equirectangular distance in meters. One degree of latitude is `111320` meters, and a null argument returns NULL. `geo_within_radius_latlon` reports whether that distance is within a radius. A null argument or a negative radius returns false. `within_radius` is the same test on a Cartesian plane. `within_box` reports whether a Cartesian point lies inside an axis-aligned box, edges included. A null argument returns false. `make_geohash` turns longitude, latitude and a bit precision into a geohash. Multiples of five bits print as base32 with type `GEOHASH(Nc)`; other precisions print as bits with type `GEOHASH(Nb)`. A null coordinate is hashed, and a column coordinate outside its range returns NULL. `to_uuid` joins two `LONG` halves into a lowercase UUID. Both null halves return NULL; one null half keeps the long-null sentinel in that half. `json_extract` reads a JSON document with a `$` path and returns `VARCHAR`. A JSON null is an empty string, a missing field is NULL, and a third argument of `1` returns a boolean. `to_char` prints a binary value decoded from `from_base64` as a hexadecimal dump. An empty binary is an empty string and null is NULL. `pg_catalog.version` returns the fixed PostgreSQL compatibility string. `pg_catalog.pg_get_userbyid` returns `public` for an argument that can convert to `INT`. `pg_catalog.pg_table_is_visible` returns `true` for an argument that can convert to `INT`. `pg_catalog.age` returns the fixed long `0` for an argument that can convert to `LONG`. `pg_catalog.current_schema` returns the fixed schema name `public`. `pg_catalog.current_database` returns the fixed database name `qdb`. `pg_catalog.pg_is_in_recovery` returns the fixed boolean `false`. `pg_catalog.pg_get_partkeydef` checks an INT-compatible argument and returns null. `pg_catalog.pg_get_expr` checks a text and an integer, with an optional boolean, and returns null. `long_sequence` is a `FROM` cursor whose `LONG` column `x` counts from 1 through `n`. `generate_series` is a `FROM` cursor over an inclusive numeric range, and also over timestamps stepped by a fixed unit (`1H` and `1000n` included) or by calendar months and years. An equijoin `a JOIN b ON a.col = b.col` can read a second table. `LEFT JOIN` keeps an unmatched left row and fills the right side with null. `RIGHT JOIN` keeps an unmatched right row at the end and fills the left side with null. `FULL JOIN` keeps both unmatched sides. `CROSS JOIN` pairs every left row with every right row and rejects an `ON` clause. A second `JOIN` keeps the earlier qualified names, and the next copy of a column is `id_3`. `ORDER BY a.col` sorts that qualified column, with nulls first. `AS` names a table, and `alias.col` on that table reads `col`. `GROUP BY alias.col` groups by that column. `length(alias.col)` keeps that spelling in the header and reads `col`. `lower(alias.col)` keeps that spelling and reads `col`. `upper(alias.col)` keeps that spelling and reads `col`. `concat(alias.col, alias.col)` keeps that spelling and reads each `col`. `left(alias.col, n)` keeps that spelling and reads `col`. `substring(alias.col, start, len)` keeps that spelling and reads `col`. A repeated column name is `name_2`, and a repeated key emits the latest right-hand row first. A leading `-` negates one column and keeps its numeric type, including `BYTE`, `SHORT` and `FLOAT`. A null stays null. Negating `-0.0` gives `0.0`, negating `0.0` gives `-0.0`, and the minimum `BYTE` or `SHORT` stays unchanged. `~` is the bitwise complement of one column. A null stays null. `BYTE` and `SHORT` widen to `INT`, a symbol becomes its `INT` key, and a date or timestamp becomes `LONG`. `and` returns whether a boolean column and another boolean are both true. A null counts as false, so the result stays `BOOLEAN` and is never null. `or` returns whether either boolean is true. A null counts as false, so `false or null` is false and `true or null` is true. `strpos` and `position` return the 1-based index of the first
//! match, `0` when it is missing, and NULL when the text or the search is
//! null. `pi` returns the `DOUBLE` constant for every row. `greatest` returns the
//! widest numeric argument and skips nulls. `to_str` formats a timestamp with a
//! constant pattern. `extract` reads one field from a timestamp. `to_date` parses a constant pattern into a `DATE`. `md5`, `sha1` and `sha256` hash text as UTF-8 and return a lowercase hex `VARCHAR`. `sin` returns the sine, `cos` the cosine, `tan` the tangent, `asin` the arcsine, `acos` the arccosine and `atan` the arctangent of a number as `DOUBLE`. `atan2` returns the arctangent of `y` and `x` as `DOUBLE`. `degrees` converts radians to degrees and `radians` converts degrees to radians, both as `DOUBLE`. `cot` returns the cotangent of a number as `DOUBLE`. `typeof` returns the type name of one value. `not` negates a boolean and returns `BOOLEAN`. A leading `not` without parentheses is that same function and names the column `not(value)`. `stddev` returns the sample standard deviation as `DOUBLE`. `stddev_samp` is that same sample deviation. `variance` returns that sample variance as `DOUBLE`. `var_samp` is that same sample variance. `bool_and` returns the boolean conjunction and is false when no row qualifies. `bool_or` returns the boolean disjunction and is false when no row qualifies. `isOrdered` returns whether each value is greater than or equal to the previous one, as `BOOLEAN`. An empty input is true. `percentile_disc` returns the smallest stored value whose cumulative share reaches a constant percentile. `percentile_cont` interpolates between the two surrounding values and returns `DOUBLE`. `quantile_cont` is that same interpolation. `quantile_disc` returns that same stored value. `first_not_null` returns the first non-null value and keeps its type, except `BYTE` and `SHORT`, which widen to `INT`. `last_not_null` returns the last such value with the same type rules. `bit_and` returns the bitwise AND and keeps `BYTE`, `SHORT` and `INT`; other numeric values widen to `LONG`. An empty `BYTE` or `SHORT` is `0`. `bit_or` returns the bitwise OR with the same type rules. `bit_xor` returns the bitwise XOR with the same type rules. `geomean` returns the geometric mean as `DOUBLE`. A non-positive value makes the result null. `skewness` returns the sample skewness as `DOUBLE` and is null with fewer than three finite values. `skewness_samp` is that same sample skewness. `kurtosis_pop` returns the population excess kurtosis as `DOUBLE` and is null when every finite value is equal. `skewness_pop` returns the population skewness as `DOUBLE` and is null when every finite value is equal. `mode` returns the most frequent value. Integers, dates and timestamps widen to `LONG`. `FLOAT` widens to `DOUBLE` and `CHAR` widens to `STRING`. `approx_median` returns an approximate median as `DOUBLE`. `approx_percentile` returns that estimate at a percentile between 0 and 1. `arg_max` returns the value at the greatest key. `arg_min` returns the value at the smallest key. `var_pop` divides the same sum of squares by the count. `stddev_pop` returns the square root of that population variance. `ksum` returns the Kahan sum of finite values as `DOUBLE`. `nsum` returns the Neumaier sum of those values, adding the compensation at the end. `approx_count_distinct` returns a `LONG` count of distinct values and `0` when none qualify. `string_agg` joins text with a one-character separator and skips nulls. `string_distinct_agg` joins the first occurrence of each text the same way. `covar_pop` returns the population covariance of two numbers as `DOUBLE`. `vwap` returns the volume-weighted average of a value and a positive weight as `DOUBLE`. `twap` returns the time-weighted average of a value held until the next designated timestamp as `DOUBLE`. `sparkline` renders a numeric sequence as a `VARCHAR` of block characters. `weighted_avg` returns the average of a value weighted by a non-zero finite weight as `DOUBLE`. `weighted_stddev` and `weighted_stddev_rel` return the reliability weighted standard deviation of a value and a positive weight as `DOUBLE`. `weighted_stddev_freq` uses the same sum and divides by one less than the total weight. `covar_samp` divides the same sum by one less than the count. `corr` returns the Pearson correlation of two numbers as `DOUBLE`. `regr_slope` divides the cross-product sum by the sum of squares of the second column. `regr_intercept` returns the matching line's intercept. `regr_r2` returns the squared correlation as `DOUBLE`. `to_timestamp` reads a microsecond count or a constant
//! pattern. `day_of_week_sunday_first` numbers Sunday as 1 and Saturday
//! as 7. `is_end_of_month` reports whether a timestamp falls on the
//! last day of its month and returns false for null. `days_in_month` returns the length of
//! the timestamp's month. `is_leap_year` reports the Gregorian
//! leap year and returns false for null. `timestamp_ceil` advances a timestamp
//! to the next period boundary. `timestamp_floor` floors a timestamp
//! to a period letter and an optional stride. `date_trunc` floors a timestamp to a
//! named unit. `week_of_year` returns the ISO week.
//! `day_of_week` counts Monday as 1 and
//! Sunday as 7. `micros` returns the UTC microsecond
//! within the millisecond. `millis` returns the UTC millisecond of
//! a timestamp. `second` returns the UTC second of a
//! timestamp. `minute` returns the UTC minute of a
//! timestamp. `hour` returns the UTC hour of a
//! timestamp. `day` returns the calendar day of a
//! timestamp. `month` returns the calendar month of a
//! timestamp. `year` returns the calendar year of a
//! timestamp. `datediff` counts periods between two
//! timestamps. `dateadd` shifts a timestamp by a
//! period. `cast` converts a column and labels
//! the result `column::type`. `nullif` returns null when its two
//! arguments are equal. `coalesce` returns the first non-null
//! value. `round_half_even` rounds a tie to the
//! even digit. `round_up` rounds away from zero
//! at the given scale. `round_down` truncates toward zero
//! at the given scale and stays `DOUBLE`. `least` returns the narrowest and
//! also skips nulls. `exp` returns `DOUBLE`. A huge input overflows to infinity and prints as
//! NULL. `log` is the base-10 logarithm and follows the same null and zero rules
//! as `ln`. `ln` returns `DOUBLE`. A negative input is NULL. `ln(0)` is negative
//! infinity, which sorts before finite values and prints as NULL. `power` returns `DOUBLE`. A non-finite result is NULL, and a null base
//! raised to `0` is `1.0`. `sqrt` returns `DOUBLE`. A negative value becomes NULL and `-0.0`
//! keeps its sign. `sign` keeps the numeric type. A `DOUBLE` of `-0.0` becomes `0.0`.
//! A null literal becomes the byte `0`. `ceil` and `ceiling` return `FLOAT` for `BYTE`, `SHORT`, `INT` and
//! `FLOAT`, and `DOUBLE` for `LONG` and `DOUBLE`. `-0.0` keeps its sign.
//! `floor` returns `FLOAT` for `BYTE`, `SHORT`, `INT` and `FLOAT`, and
//! `DOUBLE` for `LONG` and `DOUBLE`. `-0.0` keeps its sign. `round` returns `DOUBLE`. With no scale it rounds half toward positive
//! infinity. A non-zero scale rounds half away from zero.
//! `abs` returns the magnitude and keeps an integer type, except a `BYTE`,
//! which becomes `SHORT`, and a `FLOAT`, which becomes `DOUBLE`.
//! `size_pretty` prints a byte count with one decimal and a binary unit.
//! `length_bytes` counts UTF-8 bytes and returns `-1` for null text.
//! `quote_ident` quotes a text only when it is not an identifier.
//! `lpad` and `rpad` pad or trim to a width. Two arguments pad with spaces.
//! A negative width is NULL. `to_lowercase` and `to_uppercase` are the same functions as `lower`
//! and `upper`. `split_part` returns one field around a delimiter. Index 1 is the
//! first field and a negative index counts from the end. Index 0 is rejected.
//! An aggregate without `GROUP BY` returns one
//! row, or none when `LIMIT` removes it.
//! `GROUP BY` of one column returns one row per distinct value, in first-seen
//! order until `ORDER BY` sorts it. `-0.0` and `0.0` stay in different groups.
//! Anything else, including `SELECT 1`, DML and joins, returns
//! `unsupported`.
//! Comparison with a NULL literal follows the QuestDB 10.1.0 result captured for
//! this fixture: `col = NULL` keeps nulls and `col != NULL` keeps non-nulls.
//! Inequalities with a null on either side do not match.

mod exec;
mod parse;

pub use exec::{execute, execute_numeric_in_subqueries, render_tsv, QueryResult};
pub use parse::{
    date_from_literal, parse_query, timestamp_from_literal, CmpOp, ConcatArg, Filter, Query,
};
