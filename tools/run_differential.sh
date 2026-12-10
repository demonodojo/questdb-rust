#!/usr/bin/env bash
# Compare the Rust reader with captured QuestDB 10.1.0 results.
# If the reference HTTP server is already listening, also check row counts live.
# Missing reference server is reported; it is not treated as a passing live run.
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"
BIN="$(
  cargo build -p qdb-server --bin qdb --message-format=json \
    | python3 -c 'import json,sys
for line in sys.stdin:
    event = json.loads(line)
    target = event.get("target") or {}
    if event.get("reason") == "compiler-artifact" and target.get("name") == "qdb" and "bin" in target.get("kind", []):
        print(event.get("executable") or "")
'
)"
if [[ ! -x "$BIN" ]]; then
  echo "error: qdb binary was not produced" >&2
  exit 1
fi
sort_tsv() {
  local src="$1"
  local dest="$2"
  {
    head -n 1 "$src"
    tail -n +2 "$src" | LC_ALL=C sort
  } > "$dest"
}

compare_captured() {
  local data="$1"
  shift
  local count=0
  while [[ $# -ge 2 ]]; do
    local name="$1"
    local sql="$2"
    shift 2
    local got expected
    got="$(mktemp)"
    expected="$(mktemp)"
    "$BIN" query --data-dir "$data" --sql "$sql" > "$got"
    # GROUP BY without ORDER BY has no defined row order in 10.1.0.
    if [[ "$sql" == *"GROUP BY"* && "$sql" != *"ORDER BY"* ]]; then
      sort_tsv "$data/expected/${name}.tsv" "$expected"
      sort_tsv "$got" "$got.sorted"
      mv "$got.sorted" "$got"
    else
      cp "$data/expected/${name}.tsv" "$expected"
    fi
    if ! diff -u "$expected" "$got"; then
      echo "error: rust output differs from captured reference for ${name}" >&2
      rm -f "$got" "$expected"
      exit 1
    fi
    rm -f "$got" "$expected"
    count=$((count + 1))
  done
  echo "captured-oracle: ${count} queries match ${data#"$ROOT_DIR/"}/expected"
}

compare_captured_numeric() {
  local data="$1"
  local manifest="$2"
  local captures="$3"
  DIFF_BIN="$BIN" python3 - "$data" "$manifest" "$captures" <<'PY'
import json
import os
import struct
import subprocess
import sys
from pathlib import Path

data = Path(sys.argv[1])
manifest = [line.rstrip("\n").split("\t", 1) for line in Path(sys.argv[2]).read_text().splitlines()]
captures = [json.loads(line) for line in Path(sys.argv[3]).read_text().splitlines()]
if len(manifest) != len(captures):
    raise SystemExit("numeric manifest and oracle captures differ in length")
for (name, sql), oracle in zip(manifest, captures):
    expected = (data / "expected" / f"{name}.tsv").read_text().splitlines()
    actual = subprocess.check_output(
        [os.environ["DIFF_BIN"], "query", "--data-dir", str(data), "--sql", sql],
        text=True,
    ).splitlines()
    if not expected or not actual or expected[0] != actual[0] or len(expected) != len(actual):
        raise SystemExit(f"header or row-count mismatch for {name}")
    numeric_type = oracle["columns"][0]["type"] in ("FLOAT", "DOUBLE")
    for row_number, (expected_row, actual_row) in enumerate(zip(expected[1:], actual[1:]), 1):
        if expected_row == actual_row:
            continue
        if not numeric_type:
            raise SystemExit(f"text mismatch for {name} row {row_number}: {actual_row!r} != {expected_row!r}")
        try:
            expected_number = float(expected_row)
            actual_number = float(actual_row)
        except ValueError as error:
            raise SystemExit(f"non-numeric mismatch for {name} row {row_number}") from error
        if struct.pack("!d", expected_number) != struct.pack("!d", actual_number):
            raise SystemExit(f"numeric value mismatch for {name} row {row_number}: {actual_row!r} != {expected_row!r}")
print(f"captured-oracle: {len(manifest)} temporal numeric queries match by exact f64 value")
PY
}

compare_captured "$ROOT_DIR/tests/fixtures/h1" \
  select_star "SELECT * FROM sensors ORDER BY ts" \
  id_gt_1 "SELECT id, note, location, tag FROM sensors WHERE id > 1" \
  madrid "SELECT ts, location, tag FROM sensors WHERE location = 'madrid' ORDER BY ts" \
  ok_true "SELECT id, ok FROM sensors WHERE ok = true ORDER BY ts" \
  id_null "SELECT id FROM sensors WHERE id = NULL" \
  where_or "SELECT id FROM sensors WHERE id = 1 OR id = 2 ORDER BY ts" \
  where_and "SELECT id FROM sensors WHERE id = 1 AND ok = true ORDER BY ts" \
  where_precedence "SELECT id FROM sensors WHERE id = 1 OR id = 2 AND ok = false ORDER BY ts" \
  where_parentheses "SELECT id FROM sensors WHERE (id = 1 OR id = 2) AND ok = false ORDER BY ts" \
  where_alias_or "SELECT s.id FROM sensors AS s WHERE s.id = 1 OR s.id = 2 ORDER BY s.ts" \
  where_between_and "SELECT id FROM sensors WHERE id = 1 AND id BETWEEN 1 AND 2 ORDER BY ts" \
  where_or_null "SELECT id FROM sensors WHERE id = NULL OR id = -1 ORDER BY ts" \
  where_in "SELECT id FROM sensors WHERE id IN (1, -1) ORDER BY ts" \
  where_not_in "SELECT id FROM sensors WHERE id NOT IN (1, -1) ORDER BY ts" \
  where_in_null "SELECT id FROM sensors WHERE id IN (NULL, 1) ORDER BY ts" \
  where_not_in_null "SELECT id FROM sensors WHERE id NOT IN (NULL, 1) ORDER BY ts" \
  where_not_in_null_member_only "SELECT id FROM sensors WHERE id NOT IN (99, NULL) ORDER BY ts" \
  where_not_in_float_int "SELECT ts, score FROM sensors WHERE score NOT IN (2) ORDER BY ts" \
  where_not_in_float_int_null "SELECT ts, score FROM sensors WHERE score NOT IN (2, NULL) ORDER BY ts" \
  where_in_alias "SELECT s.id FROM sensors AS s WHERE s.id IN (1, -1) ORDER BY s.ts" \
  where_in_duplicates "SELECT id FROM sensors WHERE id IN (1, 1) ORDER BY ts" \
  where_in_and "SELECT id FROM sensors WHERE id IN (1, -1) AND ok = false ORDER BY ts" \
  where_in_or "SELECT id FROM sensors WHERE id = 1 OR id IN (-1, 2) ORDER BY ts" \
  where_in_text "SELECT note FROM sensors WHERE note IN ('alpha', '') ORDER BY ts" \
  where_not_in_mixed_null "SELECT id FROM sensors WHERE id NOT IN (1, NULL) OR id = 1 ORDER BY ts" \
  where_like_prefix "SELECT id, note FROM sensors WHERE note LIKE 'a%' ORDER BY ts" \
  where_ilike_prefix "SELECT id, note FROM sensors WHERE note ILIKE 'A%' ORDER BY ts" \
  where_not_like_prefix "SELECT id, note FROM sensors WHERE note NOT LIKE 'a%' ORDER BY ts" \
  where_not_ilike_prefix "SELECT id, note FROM sensors WHERE note NOT ILIKE 'A%' ORDER BY ts" \
  where_like_null "SELECT id FROM sensors WHERE note LIKE NULL ORDER BY ts" \
  where_not_like_null "SELECT id FROM sensors WHERE note NOT LIKE NULL ORDER BY ts" \
  where_like_empty "SELECT id FROM sensors WHERE note LIKE '' ORDER BY ts" \
  where_not_like_empty "SELECT id FROM sensors WHERE note NOT LIKE '' ORDER BY ts" \
  where_ilike_alias "SELECT s.id FROM sensors AS s WHERE s.note ILIKE 'A%' ORDER BY s.ts" \
  where_like_escaped "SELECT id FROM sensors WHERE note LIKE 'a\\%' ORDER BY ts" \
  where_like_underscore "SELECT id FROM sensors WHERE note LIKE 'a_pha' ORDER BY ts" \
  where_like_and "SELECT id FROM sensors WHERE note LIKE 'a%' AND ok = true ORDER BY ts" \
  where_ilike_or "SELECT id FROM sensors WHERE id = 2 OR note ILIKE 'A%' ORDER BY ts" \
  where_ilike_symbol "SELECT id FROM sensors WHERE location ILIKE 'MA%' ORDER BY ts" \
  where_not_ilike_or "SELECT id FROM sensors WHERE note NOT ILIKE 'A%' OR id = 1 ORDER BY ts" \
  where_regex_prefix "SELECT id, note FROM sensors WHERE note ~ '^a' ORDER BY ts" \
  where_regex_search "SELECT id, note FROM sensors WHERE note ~ 'a.*' ORDER BY ts" \
  where_not_regex_search "SELECT id, note FROM sensors WHERE note !~ 'a.*' ORDER BY ts" \
  where_regex_class "SELECT id FROM sensors WHERE note ~ '[a-z]+' ORDER BY ts" \
  where_regex_alt "SELECT id FROM sensors WHERE note ~ 'alpha|βeta' ORDER BY ts" \
  where_regex_unicode "SELECT id FROM sensors WHERE note ~ '^β' ORDER BY ts" \
  where_regex_hex_escape "SELECT id FROM sensors WHERE note ~ '^\\x{03B2}' ORDER BY ts" \
  where_regex_null "SELECT id FROM sensors WHERE note ~ NULL ORDER BY ts" \
  where_not_regex_null "SELECT id FROM sensors WHERE note !~ NULL ORDER BY ts" \
  where_regex_empty "SELECT id FROM sensors WHERE note ~ '' ORDER BY ts" \
  where_not_regex_empty "SELECT id FROM sensors WHERE note !~ '' ORDER BY ts" \
  where_regex_alias "SELECT s.id FROM sensors AS s WHERE s.note ~ '^a' ORDER BY s.ts" \
  where_regex_symbol "SELECT id FROM sensors WHERE location ~ '^ma' ORDER BY ts" \
  where_regex_and "SELECT id FROM sensors WHERE note ~ '^a' AND ok = true ORDER BY ts" \
  where_regex_or "SELECT id FROM sensors WHERE id = 2 OR note ~ '^a' ORDER BY ts" \
  where_not_regex_or "SELECT id FROM sensors WHERE note !~ '^a' OR id = 1 ORDER BY ts" \
  where_regex_null_type "SELECT id FROM sensors WHERE note ~ NULL" \
  where_not_eq "SELECT id FROM sensors WHERE NOT id = 1 ORDER BY ts" \
  where_not_group "SELECT id FROM sensors WHERE NOT (id = 1 OR id = -1) ORDER BY ts" \
  where_not_precedence "SELECT id FROM sensors WHERE NOT id = 1 AND ok = true ORDER BY ts" \
  where_not_or_rhs "SELECT id FROM sensors WHERE id = 1 OR NOT id = -1 ORDER BY ts" \
  where_not_nested "SELECT id FROM sensors WHERE NOT NOT (id = 1) ORDER BY ts" \
  where_not_regex "SELECT id FROM sensors WHERE NOT (note ~ '^a') ORDER BY ts" \
  where_not_in "SELECT id FROM sensors WHERE NOT (id IN (1, -1)) ORDER BY ts" \
  where_not_boolean_column "SELECT id FROM sensors WHERE NOT ok ORDER BY ts" \
  where_boolean_column "SELECT id FROM sensors WHERE ok ORDER BY ts" \
  where_boolean_true "SELECT id FROM sensors WHERE true ORDER BY ts" \
  where_boolean_false "SELECT id FROM sensors WHERE false ORDER BY ts" \
  where_not_null_literal "SELECT id FROM sensors WHERE NOT NULL ORDER BY ts" \
  where_not_false_literal "SELECT id FROM sensors WHERE NOT false ORDER BY ts" \
  where_not_and_boolean_column "SELECT id FROM sensors WHERE NOT (id = 1) AND ok ORDER BY ts" \
  where_not_alias "SELECT s.id FROM sensors AS s WHERE NOT (s.note ~ '^a') ORDER BY s.ts" \
  where_not_lim0 "SELECT id FROM sensors WHERE NOT (id = 1) LIMIT 0" \
  where_cols_id_eq_self "SELECT id FROM sensors WHERE id = id ORDER BY ts" \
  where_cols_id_ne_self "SELECT id FROM sensors WHERE id <> id ORDER BY ts" \
  where_cols_id_ge_self "SELECT id FROM sensors WHERE id >= id ORDER BY ts" \
  where_cols_id_le_self "SELECT id FROM sensors WHERE id <= id ORDER BY ts" \
  where_cols_long_int_eq "SELECT id FROM sensors WHERE id = flags ORDER BY ts" \
  where_cols_long_int_ne "SELECT id FROM sensors WHERE id != flags ORDER BY ts" \
  where_cols_double_float_eq "SELECT id FROM sensors WHERE reading = score ORDER BY ts" \
  where_cols_double_float_gt "SELECT id FROM sensors WHERE reading > score ORDER BY ts" \
  where_cols_double_long_eq "SELECT id FROM sensors WHERE reading = id ORDER BY ts" \
  where_cols_string_symbol_eq "SELECT id FROM sensors WHERE note = location ORDER BY ts" \
  where_cols_symbol_varchar_lt "SELECT id FROM sensors WHERE location < tag ORDER BY ts" \
  where_cols_long_symbol "SELECT id FROM sensors WHERE id = location ORDER BY ts" \
  where_cols_long_char "SELECT id FROM sensors WHERE id = ch ORDER BY ts" \
  where_cols_date_timestamp_lt "SELECT id FROM sensors WHERE day < ts ORDER BY ts" \
  where_cols_timestamp_date_lt "SELECT id FROM sensors WHERE ts < day ORDER BY ts" \
  where_cols_boolean_eq_self "SELECT id FROM sensors WHERE ok = ok ORDER BY ts" \
  where_cols_alias "SELECT s.id FROM sensors AS s WHERE s.reading = s.score ORDER BY s.ts" \
  where_cols_compound "SELECT id FROM sensors WHERE id = flags OR reading > score AND ok = true ORDER BY ts" \
  where_cols_not "SELECT id FROM sensors WHERE NOT (id = flags) ORDER BY ts" \
  where_cols_lim0_valid "SELECT id FROM sensors WHERE id = flags LIMIT 0" \
  where_expr_id_add_gt_2 "SELECT id FROM sensors WHERE id + 1 > 2 ORDER BY ts" \
  where_expr_id_gt_flags_add "SELECT id FROM sensors WHERE id > flags + 1 ORDER BY ts" \
  where_expr_id_add_gt_flags "SELECT id FROM sensors WHERE id + 1 > flags ORDER BY ts" \
  where_expr_id_mul_eq_flags "SELECT id FROM sensors WHERE id * 2 = flags ORDER BY ts" \
  where_expr_id_add_gt_1 "SELECT id FROM sensors WHERE id + 1 > 1 ORDER BY ts" \
  where_expr_id_div_lt_0 "SELECT id FROM sensors WHERE id / 1 < 0 ORDER BY ts" \
  where_expr_or "SELECT id FROM sensors WHERE id + 1 > 2 OR ok = true ORDER BY ts" \
  where_expr_alias "SELECT s.id FROM sensors s WHERE s.id + 1 > 1 ORDER BY s.ts" \
  where_expr_null "SELECT id FROM sensors WHERE id + NULL = 0 ORDER BY ts" \
  where_expr_abs_id "SELECT id FROM sensors WHERE abs(id) > 1 ORDER BY ts" \
  where_expr_length_note "SELECT id FROM sensors WHERE length(note) > 3 ORDER BY ts" \
  where_expr_lower_note "SELECT id FROM sensors WHERE lower(note) = 'alpha' ORDER BY ts" \
  where_expr_id_gt_abs_flags "SELECT id FROM sensors WHERE id > abs(flags) ORDER BY ts" \
  where_expr_abs_both "SELECT id FROM sensors WHERE abs(id) < abs(flags) ORDER BY ts" \
  where_expr_func_or "SELECT id FROM sensors WHERE abs(id) = 1 OR length(note) > 3 ORDER BY ts" \
  where_expr_abs_alias "SELECT s.id FROM sensors s WHERE abs(s.id) > 1 ORDER BY s.ts" \
  where_expr_abs_null "SELECT id FROM sensors WHERE abs(id) > NULL ORDER BY ts" \
  where_expr_chain_precedence "SELECT id FROM sensors WHERE id + flags * 2 = code ORDER BY ts" \
  where_expr_constant_precedence "SELECT id FROM sensors WHERE id + 1 * 2 > 2 ORDER BY ts" \
  where_expr_parenthesized "SELECT id FROM sensors WHERE (id + flags) * 2 > 20 ORDER BY ts" \
  where_expr_function_arithmetic "SELECT id FROM sensors WHERE abs(id) + 1 > 2 ORDER BY ts" \
  where_expr_float_arithmetic "SELECT id FROM sensors WHERE reading * 2 > 2 ORDER BY ts" \
  where_expr_left_associative "SELECT id FROM sensors WHERE id + 1 + flags > 12 ORDER BY ts" \
  where_expr_chain_null "SELECT id FROM sensors WHERE id + NULL * 2 = NULL ORDER BY ts" \
  where_expr_decimal_literal "SELECT id FROM sensors WHERE id + 1.5 > 2 ORDER BY ts" \
  where_expr_float_columns "SELECT id FROM sensors WHERE score + score > 0 ORDER BY ts" \
  where_expr_int_real "SELECT id FROM sensors WHERE flags + 1.5 > 2 ORDER BY ts" \
  where_expr_modulo "SELECT id FROM sensors WHERE id % 2 = 0 ORDER BY ts" \
  where_expr_symbol_key "SELECT id FROM sensors WHERE location + 1 > 0 ORDER BY ts" \
  where_expr_long_overflow "SELECT id FROM sensors WHERE id + 9223372036854775807 > 0 ORDER BY ts" \
  where_expr_int_overflow "SELECT id FROM sensors WHERE flags + 2147483647 > 0 ORDER BY ts" \
  where_expr_div_zero "SELECT id FROM sensors WHERE id / 0 > 0 ORDER BY ts" \
  where_expr_function_alias "SELECT s.id FROM sensors s WHERE abs(s.id) + 1 > 2 ORDER BY s.ts" \
  where_expr_float_rounding "SELECT id FROM sensors WHERE score * 16777217 = 20971520.0 ORDER BY ts" \
  where_expr_float_rounding_gt "SELECT id FROM sensors WHERE score * 16777217 > 20971520.0 ORDER BY ts" \
  where_expr_float_null "SELECT id FROM sensors WHERE cast(id AS FLOAT) + 1 > 0 ORDER BY ts" \
  where_expr_int_null "SELECT id FROM sensors WHERE cast(id AS INT) + 1 > 0 ORDER BY ts" \
  where_expr_ts_plus_int "SELECT id FROM sensors WHERE ts + 1 > ts ORDER BY ts" \
  where_expr_ts_minus_ts "SELECT id FROM sensors WHERE ts - ts = 0 ORDER BY ts" \
  where_expr_day_plus_int "SELECT id FROM sensors WHERE day + 1 > day ORDER BY ts" \
  where_expr_day_minus_day "SELECT id FROM sensors WHERE day - day = 0 ORDER BY ts" \
  where_expr_day_plus_double "SELECT id FROM sensors WHERE day + 1.0 > 0 ORDER BY ts" \
  where_expr_day_plus_ts "SELECT id FROM sensors WHERE day + ts > 0 ORDER BY ts" \
  where_expr_ts_minus_day "SELECT id FROM sensors WHERE ts - day > 0 ORDER BY ts" \
  where_expr_day_minus_ts_gt0 "SELECT id FROM sensors WHERE day - ts > 0 ORDER BY ts" \
  where_expr_int_plus_ts "SELECT id FROM sensors WHERE 1 + ts > ts ORDER BY ts" \
  where_expr_ts_mul_int "SELECT id FROM sensors WHERE ts * 2 > 0 ORDER BY ts" \
  where_expr_day_mul_int "SELECT id FROM sensors WHERE day * 2 > 0 ORDER BY ts" \
  where_expr_long_min_null "SELECT id FROM sensors WHERE (id - 9223372036854775807 - 1 - id) = NULL ORDER BY ts" \
  where_expr_long_min_div_null "SELECT id FROM sensors WHERE (id - 9223372036854775807 - 1 - id) / -1 = NULL ORDER BY ts" \
  where_expr_int_min_null "SELECT id FROM sensors WHERE (cast(id AS INT) - 2147483647 - 1 - cast(id AS INT)) = NULL ORDER BY ts" \
  where_expr_int_min_div_null "SELECT id FROM sensors WHERE (cast(id AS INT) - 2147483647 - 1 - cast(id AS INT)) / -1 = NULL ORDER BY ts" \
  where_expr_ts_overflow_neg "SELECT id FROM sensors WHERE ts + 9223372036854775807 < 0 ORDER BY ts" \
  where_expr_day_overflow_neg "SELECT id FROM sensors WHERE day + 9223372036854775807 < 0 ORDER BY ts" \
  where_expr_day_overflow_pos "SELECT id FROM sensors WHERE day + 9223372036854775807 > 0 ORDER BY ts" \
  where_expr_byte_short "SELECT id FROM sensors WHERE b + code > 5 ORDER BY ts" \
  where_expr_byte_short_div "SELECT id FROM sensors WHERE code / b > 1 ORDER BY ts" \
  where_expr_byte_byte_mod "SELECT id FROM sensors WHERE b % 2 = 1 ORDER BY ts" \
  where_expr_float_div0 "SELECT id FROM sensors WHERE score / 0.0 > 0 ORDER BY ts" \
  where_expr_float_mod0 "SELECT id FROM sensors WHERE score % 0.0 > 0 ORDER BY ts" \
  where_expr_double_div0 "SELECT id FROM sensors WHERE reading / 0.0 > 0 ORDER BY ts" \
  where_expr_double_mod0 "SELECT id FROM sensors WHERE reading % 0.0 > 0 ORDER BY ts" \
  where_expr_nested_null_float "SELECT id FROM sensors WHERE (cast(score AS FLOAT) + 1) * 2 > 0 ORDER BY ts" \
  where_expr_nested_null_double "SELECT id FROM sensors WHERE (cast(reading AS DOUBLE) / 0.0) + 1 > 0 ORDER BY ts" \
  where_expr_null_nested "SELECT id FROM sensors WHERE (cast(id AS FLOAT) + NULL) * 2 = NULL ORDER BY ts" \
  where_expr_int_double_add "SELECT id FROM sensors WHERE id + 1.5 > 2 ORDER BY ts" \
  where_expr_double_int_add "SELECT id FROM sensors WHERE 1.5 + id > 2 ORDER BY ts" \
  where_expr_int_double_div "SELECT id FROM sensors WHERE id / 2.0 > 0.5 ORDER BY ts" \
  where_expr_int_double_mod "SELECT id FROM sensors WHERE id % 2.0 = 1.0 ORDER BY ts" \
  where_expr_float_int_mod "SELECT id FROM sensors WHERE score % 2 > 0.5 ORDER BY ts" \
  where_expr_double_double_mod "SELECT id FROM sensors WHERE reading % 2.0 = 1.5 ORDER BY ts" \
  where_expr_inf_compare "SELECT id FROM sensors WHERE reading * 1e308 * 1e308 > 1e308 ORDER BY ts" \
  where_expr_inf_eq_inf "SELECT id FROM sensors WHERE reading * 1e308 * 1e308 = reading * 1e308 * 1e308 ORDER BY ts" \
  where_expr_nan_gt "SELECT id FROM sensors WHERE (reading * 1e308 * 1e308) - (reading * 1e308 * 1e308) > 0 ORDER BY ts" \
  where_expr_nan_eq_null "SELECT id FROM sensors WHERE (reading * 1e308 * 1e308) - (reading * 1e308 * 1e308) = NULL ORDER BY ts" \
  where_expr_scientific_max_finite "SELECT id FROM sensors WHERE reading < 1.7976931348623157e308 ORDER BY ts" \
  where_expr_scientific_min_subnormal "SELECT id FROM sensors WHERE reading > 4.9e-324 ORDER BY ts" \
  where_expr_scientific_signed "SELECT id FROM sensors WHERE reading * 1E+2 > 0 ORDER BY ts" \
  where_expr_matrix_byte_short_add "SELECT id FROM sensors WHERE b + code > 0 ORDER BY ts" \
  where_expr_matrix_byte_short_sub "SELECT id FROM sensors WHERE b - code < 0 ORDER BY ts" \
  where_expr_matrix_byte_short_mul "SELECT id FROM sensors WHERE b * code < 0 ORDER BY ts" \
  where_expr_matrix_byte_short_div "SELECT id FROM sensors WHERE b / code > 0 ORDER BY ts" \
  where_expr_matrix_byte_short_mod "SELECT id FROM sensors WHERE b % code != 0 ORDER BY ts" \
  where_expr_matrix_int_long_add "SELECT id FROM sensors WHERE flags + id > 0 ORDER BY ts" \
  where_expr_matrix_int_long_sub "SELECT id FROM sensors WHERE flags - id > 0 ORDER BY ts" \
  where_expr_matrix_int_long_mul "SELECT id FROM sensors WHERE flags * id < 0 ORDER BY ts" \
  where_expr_matrix_int_long_div "SELECT id FROM sensors WHERE flags / id > 0 ORDER BY ts" \
  where_expr_matrix_int_long_mod "SELECT id FROM sensors WHERE flags % id != 0 ORDER BY ts" \
  where_expr_matrix_long_float_add "SELECT id FROM sensors WHERE id + score > 0 ORDER BY ts" \
  where_expr_matrix_long_float_sub "SELECT id FROM sensors WHERE id - score > 0 ORDER BY ts" \
  where_expr_matrix_long_float_mul "SELECT id FROM sensors WHERE id * score < 0 ORDER BY ts" \
  where_expr_matrix_long_float_div "SELECT id FROM sensors WHERE id / score > 0 ORDER BY ts" \
  where_expr_matrix_long_float_mod "SELECT id FROM sensors WHERE id % score < 0 ORDER BY ts" \
  where_expr_matrix_float_double_add "SELECT id FROM sensors WHERE score + reading > 0 ORDER BY ts" \
  where_expr_matrix_float_double_sub "SELECT id FROM sensors WHERE score - reading < 0 ORDER BY ts" \
  where_expr_matrix_float_double_mul "SELECT id FROM sensors WHERE score * reading < 0 ORDER BY ts" \
  where_expr_matrix_float_double_div "SELECT id FROM sensors WHERE score / reading > 0 ORDER BY ts" \
  where_expr_matrix_float_double_mod "SELECT id FROM sensors WHERE score % reading < 0 ORDER BY ts" \
  where_expr_matrix_int_null_ne_zero "SELECT id FROM sensors WHERE flags != 0 ORDER BY ts" \
  where_expr_matrix_double_null_ne_zero "SELECT id FROM sensors WHERE reading != 0 ORDER BY ts" \
  where_expr_ts_minus_long_min "SELECT id FROM sensors WHERE ts - -9223372036854775808 > 0 ORDER BY ts" \
  order_id "SELECT id FROM sensors ORDER BY id" \
  limit_order_id "SELECT id FROM sensors ORDER BY id LIMIT 2" \
  limit_ts "SELECT id FROM sensors ORDER BY ts LIMIT 1" \
  limit_plain "SELECT id FROM sensors LIMIT 2" \
  limit_filtered "SELECT id FROM sensors WHERE id != NULL ORDER BY id LIMIT 1" \
  limit_neg "SELECT id FROM sensors ORDER BY id LIMIT -1" \
  limit_zero "SELECT id FROM sensors ORDER BY id LIMIT 0" \
  limit_range "SELECT id FROM sensors ORDER BY id LIMIT 1, 3" \
  limit_plain "SELECT id FROM sensors ORDER BY id LIMIT -2, 1" \
  limit_order_id "SELECT id FROM sensors ORDER BY id LIMIT ,2" \
  desc_id "SELECT id FROM sensors ORDER BY id DESC" \
  desc_id_limit "SELECT id FROM sensors ORDER BY id DESC LIMIT 2" \
  desc_id_last "SELECT id FROM sensors ORDER BY id DESC LIMIT -1" \
  asc_reading "SELECT reading FROM sensors ORDER BY reading" \
  desc_reading "SELECT reading FROM sensors ORDER BY reading DESC" \
  desc_note "SELECT note FROM sensors ORDER BY note DESC" \
  desc_location "SELECT location FROM sensors ORDER BY location DESC" \
  desc_score "SELECT score FROM sensors ORDER BY score DESC" \
  order_location_id "SELECT id FROM sensors ORDER BY location, id" \
  order_location_id_desc "SELECT id FROM sensors ORDER BY location, id DESC" \
  order_location_desc_id "SELECT id FROM sensors ORDER BY location DESC, id" \
  order_reading_id "SELECT id FROM sensors ORDER BY reading, id" \
  order_reading_desc_id "SELECT id FROM sensors ORDER BY reading DESC, id" \
  order_location "SELECT id FROM sensors ORDER BY location" \
  order_location_id_limit "SELECT id FROM sensors ORDER BY location, id LIMIT 2" \
  order_ts_id_mixed "SELECT id FROM sensors ORDER BY ts, id DESC LIMIT -2, 1" \
  count_all "SELECT count() FROM sensors" \
  count_id "SELECT count(id) FROM sensors" \
  count_note "SELECT count(note) FROM sensors" \
  count_reading "SELECT count(reading) FROM sensors" \
  count_ch "SELECT count(ch) FROM sensors" \
  count_byte "SELECT count(b) FROM sensors" \
  count_one "SELECT count() FROM sensors WHERE id = NULL" \
  count_two "SELECT count() FROM sensors WHERE location = 'madrid'" \
  count_zero "SELECT count() FROM sensors WHERE id > 100" \
  count_limit_zero "SELECT count() FROM sensors LIMIT 0" \
  group_id "SELECT id, count() FROM sensors GROUP BY id" \
  group_id_order "SELECT id, count() FROM sensors GROUP BY id ORDER BY id" \
  group_id_desc "SELECT id, count() FROM sensors GROUP BY id ORDER BY id DESC" \
  group_id_limit "SELECT id, count() FROM sensors GROUP BY id ORDER BY id LIMIT 2" \
  group_id_tail "SELECT id, count() FROM sensors GROUP BY id ORDER BY id LIMIT -2, 1" \
  group_id_limit_zero "SELECT id, count() FROM sensors GROUP BY id ORDER BY id LIMIT 0" \
  group_id_note "SELECT id, count(note) FROM sensors GROUP BY id ORDER BY id" \
  group_id_ch "SELECT id, count(ch) FROM sensors GROUP BY id ORDER BY id" \
  group_id_byte "SELECT id, count(b) FROM sensors GROUP BY id ORDER BY id" \
  group_location "SELECT location, count() FROM sensors GROUP BY location ORDER BY location" \
  group_note "SELECT note, count() FROM sensors GROUP BY note ORDER BY note" \
  group_reading "SELECT reading, count() FROM sensors GROUP BY reading ORDER BY reading" \
  group_ch "SELECT ch, count() FROM sensors GROUP BY ch ORDER BY ch" \
  group_empty "SELECT id, count() FROM sensors WHERE id > 100 GROUP BY id" \
  group_madrid "SELECT location, count() FROM sensors WHERE location = 'madrid' GROUP BY location" \
  group_case "SELECT ID, COUNT() FROM sensors GROUP BY ID ORDER BY ID" \
  group_count_location "SELECT count() FROM sensors GROUP BY location ORDER BY location" \
  min_id "SELECT min(id) FROM sensors" \
  max_id "SELECT max(id) FROM sensors" \
  min_note "SELECT min(note) FROM sensors" \
  max_note "SELECT max(note) FROM sensors" \
  min_reading "SELECT min(reading) FROM sensors" \
  max_reading "SELECT max(reading) FROM sensors" \
  min_null "SELECT min(id) FROM sensors WHERE id > 100" \
  min_ok "SELECT min(ok) FROM sensors" \
  max_ok "SELECT max(ok) FROM sensors" \
  min_ch "SELECT min(ch) FROM sensors" \
  min_ch_null "SELECT min(ch) FROM sensors WHERE ch = ''" \
  min_b "SELECT min(b) FROM sensors" \
  min_code "SELECT min(code) FROM sensors" \
  min_flags "SELECT min(flags) FROM sensors" \
  max_flags "SELECT max(flags) FROM sensors" \
  min_ts "SELECT min(ts) FROM sensors" \
  max_ts "SELECT max(ts) FROM sensors" \
  min_day "SELECT min(day) FROM sensors" \
  max_day "SELECT max(day) FROM sensors" \
  min_tag "SELECT min(tag) FROM sensors" \
  max_tag "SELECT max(tag) FROM sensors" \
  min_location "SELECT min(location) FROM sensors" \
  max_location "SELECT max(location) FROM sensors" \
  min_score "SELECT min(score) FROM sensors" \
  max_score "SELECT max(score) FROM sensors" \
  min_case "SELECT MIN(ID) FROM sensors" \
  min_limit_zero "SELECT min(id) FROM sensors LIMIT 0" \
  group_min_id "SELECT location, min(id) FROM sensors GROUP BY location ORDER BY location" \
  group_min_by_value "SELECT location, min(id) FROM sensors GROUP BY location ORDER BY min(id)" \
  group_max_note "SELECT location, max(note) FROM sensors GROUP BY location ORDER BY location" \
  group_max_reading "SELECT id, max(reading) FROM sensors GROUP BY id ORDER BY id" \
  group_min_reading "SELECT location, min(reading) FROM sensors GROUP BY location ORDER BY location" \
  sum_id "SELECT sum(id) FROM sensors" \
  sum_reading "SELECT sum(reading) FROM sensors" \
  sum_score "SELECT sum(score) FROM sensors" \
  sum_b "SELECT sum(b) FROM sensors" \
  sum_code "SELECT sum(code) FROM sensors" \
  sum_flags "SELECT sum(flags) FROM sensors" \
  sum_b_zero "SELECT sum(b) FROM sensors WHERE b = 0" \
  sum_null "SELECT sum(id) FROM sensors WHERE id > 100" \
  sum_neg_zero "SELECT sum(reading) FROM sensors WHERE id = -1" \
  sum_zeros "SELECT sum(reading) FROM sensors WHERE reading = 0.0" \
  sum_ts "SELECT sum(ts) FROM sensors" \
  sum_day "SELECT sum(day) FROM sensors" \
  sum_location "SELECT sum(location) FROM sensors" \
  sum_case "SELECT SUM(ID) FROM sensors" \
  sum_limit_zero "SELECT sum(id) FROM sensors LIMIT 0" \
  group_sum_id "SELECT location, sum(id) FROM sensors GROUP BY location ORDER BY location" \
  group_sum_by_value "SELECT sum(id) FROM sensors GROUP BY location ORDER BY sum(id)" \
  group_sum_reading "SELECT id, sum(reading) FROM sensors GROUP BY id ORDER BY id" \
  group_sum_score "SELECT location, sum(score) FROM sensors GROUP BY location ORDER BY location" \
  avg_id "SELECT avg(id) FROM sensors" \
  avg_reading "SELECT avg(reading) FROM sensors" \
  avg_score "SELECT avg(score) FROM sensors" \
  avg_b "SELECT avg(b) FROM sensors" \
  avg_code "SELECT avg(code) FROM sensors" \
  avg_flags "SELECT avg(flags) FROM sensors" \
  avg_ok "SELECT avg(ok) FROM sensors" \
  avg_null "SELECT avg(id) FROM sensors WHERE id > 100" \
  avg_neg_zero "SELECT avg(reading) FROM sensors WHERE id = -1" \
  avg_zeros "SELECT avg(reading) FROM sensors WHERE reading = 0.0" \
  avg_b_zero "SELECT avg(b) FROM sensors WHERE b = 0" \
  avg_ts "SELECT avg(ts) FROM sensors" \
  avg_day "SELECT avg(day) FROM sensors" \
  avg_location "SELECT avg(location) FROM sensors" \
  avg_case "SELECT AVG(ID) FROM sensors" \
  avg_limit_zero "SELECT avg(id) FROM sensors LIMIT 0" \
  group_avg_id "SELECT location, avg(id) FROM sensors GROUP BY location ORDER BY location" \
  group_avg_reading "SELECT id, avg(reading) FROM sensors GROUP BY id ORDER BY id" \
  group_avg_by_value "SELECT location, avg(id) FROM sensors GROUP BY location ORDER BY avg(id)" \
  first_id "SELECT first(id) FROM sensors" \
  last_id "SELECT last(id) FROM sensors" \
  first_reading "SELECT first(reading) FROM sensors" \
  last_reading "SELECT last(reading) FROM sensors" \
  first_ok "SELECT first(ok) FROM sensors" \
  last_ok "SELECT last(ok) FROM sensors" \
  first_note "SELECT first(note) FROM sensors" \
  last_note "SELECT last(note) FROM sensors" \
  first_ch "SELECT first(ch) FROM sensors" \
  last_tag "SELECT last(tag) FROM sensors" \
  first_ts "SELECT first(ts) FROM sensors" \
  last_day "SELECT last(day) FROM sensors" \
  first_location "SELECT first(location) FROM sensors" \
  last_location "SELECT last(location) FROM sensors" \
  first_null "SELECT first(id) FROM sensors WHERE id > 100" \
  first_reading_null "SELECT first(reading) FROM sensors WHERE id = 2" \
  last_empty_note "SELECT last(note) FROM sensors WHERE note = ''" \
  first_empty_ch "SELECT first(ch) FROM sensors WHERE ch = ''" \
  first_case "SELECT FIRST(ID) FROM sensors" \
  first_limit_zero "SELECT first(id) FROM sensors LIMIT 0" \
  last_score "SELECT last(score) FROM sensors" \
  group_first_id "SELECT location, first(id) FROM sensors GROUP BY location ORDER BY location" \
  group_last_id "SELECT location, last(id) FROM sensors GROUP BY location ORDER BY location" \
  group_first_reading "SELECT id, first(reading) FROM sensors GROUP BY id ORDER BY id" \
  group_first_by_value "SELECT location, first(id) FROM sensors GROUP BY location ORDER BY first(id)" \
  cd_id "SELECT count_distinct(id) FROM sensors" \
  cd_reading "SELECT count_distinct(reading) FROM sensors" \
  cd_score "SELECT count_distinct(score) FROM sensors" \
  cd_ok "SELECT count_distinct(ok) FROM sensors" \
  cd_ch "SELECT count_distinct(ch) FROM sensors" \
  cd_note "SELECT count_distinct(note) FROM sensors" \
  cd_location "SELECT count_distinct(location) FROM sensors" \
  cd_b "SELECT count_distinct(b) FROM sensors" \
  cd_flags "SELECT count_distinct(flags) FROM sensors" \
  cd_day "SELECT count_distinct(day) FROM sensors" \
  cd_ts "SELECT count_distinct(ts) FROM sensors" \
  cd_null "SELECT count_distinct(id) FROM sensors WHERE id > 100" \
  cd_null_id "SELECT count_distinct(id) FROM sensors WHERE id = NULL" \
  cd_empty_note "SELECT count_distinct(note) FROM sensors WHERE note = ''" \
  cd_empty_ch "SELECT count_distinct(ch) FROM sensors WHERE ch = ''" \
  cd_zeros "SELECT count_distinct(reading) FROM sensors WHERE reading = 0.0" \
  cd_case "SELECT COUNT_DISTINCT(ID) FROM sensors" \
  cd_limit_zero "SELECT count_distinct(id) FROM sensors LIMIT 0" \
  group_cd_id "SELECT location, count_distinct(id) FROM sensors GROUP BY location ORDER BY location" \
  group_cd_note "SELECT location, count_distinct(note) FROM sensors GROUP BY location ORDER BY location" \
  group_cd_ch "SELECT location, count_distinct(ch) FROM sensors GROUP BY location ORDER BY location" \
  group_cd_flags "SELECT location, count_distinct(flags) FROM sensors GROUP BY location ORDER BY location" \
  group_cd_by_id "SELECT id, count_distinct(note) FROM sensors GROUP BY id ORDER BY id" \
  group_cd_by_value "SELECT location, count_distinct(note) FROM sensors GROUP BY location ORDER BY count_distinct(note)" \
  concat_note_location "SELECT concat(note, location) FROM sensors" \
  concat_bang "SELECT concat(note, '!') FROM sensors" \
  concat_prefix "SELECT concat('pre-', location) FROM sensors" \
  concat_null_lit "SELECT concat(note, null) FROM sensors" \
  concat_ch "SELECT concat(ch, note) FROM sensors" \
  concat_id "SELECT concat(id, note) FROM sensors" \
  concat_reading "SELECT concat(reading, '') FROM sensors" \
  concat_day "SELECT concat(day, '') FROM sensors" \
  concat_ts "SELECT concat(ts, '') FROM sensors" \
  concat_ok "SELECT concat(ok, '') FROM sensors" \
  concat_flags "SELECT concat(flags, '') FROM sensors" \
  concat_case "SELECT CONCAT(NOTE, LOCATION) FROM sensors" \
  concat_space "SELECT concat( note , location ) FROM sensors" \
  concat_quote "SELECT concat('it''s', '!') FROM sensors LIMIT 1" \
  concat_one "SELECT concat(note) FROM sensors" \
  concat_three "SELECT concat(note, location, tag) FROM sensors" \
  concat_order "SELECT concat(note, location) FROM sensors ORDER BY concat(note, location)" \
  concat_order_note "SELECT concat(note, location) FROM sensors ORDER BY note" \
  concat_with_id "SELECT id, concat(note, location) FROM sensors ORDER BY concat(note, location)" \
  concat_limit_zero "SELECT concat(note, location) FROM sensors LIMIT 0" \
  concat_where_empty "SELECT concat(note, location) FROM sensors WHERE note = ''" \
  length_note "SELECT length(note) FROM sensors" \
  length_location "SELECT length(location) FROM sensors" \
  length_tag "SELECT length(tag) FROM sensors" \
  length_ch "SELECT length(ch) FROM sensors" \
  length_empty "SELECT length('') FROM sensors LIMIT 1" \
  length_null "SELECT length(null) FROM sensors LIMIT 1" \
  length_beta "SELECT length('βeta') FROM sensors LIMIT 1" \
  length_tokyo "SELECT length('東京') FROM sensors LIMIT 1" \
  length_case "SELECT LENGTH(NOTE) FROM sensors" \
  length_where_empty "SELECT length(note) FROM sensors WHERE note = ''" \
  length_order "SELECT length(note) FROM sensors ORDER BY length(note)" \
  length_with_id "SELECT id, length(note) FROM sensors ORDER BY length(note)" \
  length_limit_zero "SELECT length(note) FROM sensors LIMIT 0" \
  lower_note "SELECT lower(note) FROM sensors" \
  lower_location "SELECT lower(location) FROM sensors" \
  lower_tag "SELECT lower(tag) FROM sensors" \
  lower_ch "SELECT lower(ch) FROM sensors" \
  lower_beta "SELECT lower('BETA') FROM sensors LIMIT 1" \
  lower_hello "SELECT lower('Héllo') FROM sensors LIMIT 1" \
  lower_tokyo "SELECT lower('東京') FROM sensors LIMIT 1" \
  lower_empty "SELECT lower('') FROM sensors LIMIT 1" \
  lower_null "SELECT lower(null) FROM sensors LIMIT 1" \
  lower_case "SELECT LOWER(NOTE) FROM sensors" \
  lower_order "SELECT lower(note) FROM sensors ORDER BY lower(note)" \
  lower_with_id "SELECT id, lower(note) FROM sensors ORDER BY lower(note)" \
  lower_where_empty "SELECT lower(note) FROM sensors WHERE note = ''" \
  lower_limit_zero "SELECT lower(note) FROM sensors LIMIT 0" \
  upper_note "SELECT upper(note) FROM sensors" \
  upper_location "SELECT upper(location) FROM sensors" \
  upper_tag "SELECT upper(tag) FROM sensors" \
  upper_ch "SELECT upper(ch) FROM sensors" \
  upper_beta "SELECT upper('βeta') FROM sensors LIMIT 1" \
  upper_empty "SELECT upper('') FROM sensors LIMIT 1" \
  upper_null "SELECT upper(null) FROM sensors LIMIT 1" \
  upper_case "SELECT UPPER(NOTE) FROM sensors" \
  upper_order "SELECT upper(note) FROM sensors ORDER BY upper(note)" \
  upper_with_id "SELECT id, upper(note) FROM sensors ORDER BY upper(note)" \
  upper_where_empty "SELECT upper(note) FROM sensors WHERE note = ''" \
  upper_limit_zero "SELECT upper(note) FROM sensors LIMIT 0" \
  left_note "SELECT left(note, 2) FROM sensors" \
  right_note "SELECT right(note, 2) FROM sensors" \
  right_qualified_note "SELECT right(s.note, 2) FROM sensors AS s" \
  left_location "SELECT left(location, 3) FROM sensors" \
  right_tag "SELECT right(tag, 4) FROM sensors" \
  left_ch "SELECT left(ch, 1) FROM sensors" \
  left_zero "SELECT left(note, 0) FROM sensors" \
  left_long "SELECT left(note, 10) FROM sensors" \
  left_neg "SELECT left(note, -1) FROM sensors" \
  right_neg "SELECT right(note, -2) FROM sensors" \
  left_beta "SELECT left('βeta', 1) FROM sensors LIMIT 1" \
  right_tokyo "SELECT right('東京', 1) FROM sensors LIMIT 1" \
  left_null "SELECT left(null, 2) FROM sensors LIMIT 1" \
  left_empty "SELECT left('', 2) FROM sensors LIMIT 1" \
  left_case "SELECT LEFT(NOTE, 1) FROM sensors" \
  left_order "SELECT left(note, 2) FROM sensors ORDER BY left(note, 2)" \
  left_with_id "SELECT id, left(note, 1) FROM sensors ORDER BY left(note, 1)" \
  right_where_empty "SELECT right(note, 2) FROM sensors WHERE note = ''" \
  left_limit_zero "SELECT left(note, 2) FROM sensors LIMIT 0" \
  left_symbol "SELECT left(note, location) FROM sensors" \
  left_byte "SELECT left(note, b) FROM sensors" \
  sub_note "SELECT substring(note, 1, 2) FROM sensors" \
  sub_zero_start "SELECT substring(note, 0, 2) FROM sensors" \
  sub_long "SELECT substring(note, 1, 10) FROM sensors" \
  sub_neg "SELECT substring(note, -1, 4) FROM sensors" \
  sub_before "SELECT substring(note, -2, 2) FROM sensors" \
  sub_zero_len "SELECT substring(note, 0, 0) FROM sensors" \
  sub_past "SELECT substring(note, 6, 2) FROM sensors" \
  sub_beta "SELECT substring('βeta', 1, 2) FROM sensors LIMIT 1" \
  sub_null "SELECT substring(null, 1, 2) FROM sensors LIMIT 1" \
  sub_empty "SELECT substring('', 1, 2) FROM sensors LIMIT 1" \
  sub_case "SELECT SUBSTRING(NOTE, 1, 1) FROM sensors" \
  sub_ch "SELECT substring(ch, 1, 1) FROM sensors" \
  sub_tag "SELECT substring(tag, 2, 3) FROM sensors" \
  sub_location "SELECT substring(location, 1, 3) FROM sensors" \
  sub_order "SELECT substring(note, 2, 4) FROM sensors ORDER BY substring(note, 2, 4)" \
  sub_with_id "SELECT id, substring(note, 1, 1) FROM sensors ORDER BY substring(note, 1, 1)" \
  sub_where_empty "SELECT substring(note, 1, 2) FROM sensors WHERE note = ''" \
  sub_limit_zero "SELECT substring(note, 1, 2) FROM sensors LIMIT 0" \
  sub_symbol "SELECT substring(note, location, 2) FROM sensors" \
  sub_flags "SELECT substring(note, flags, 2) FROM sensors" \
  sub_null_start "SELECT substring(note, null, 2) FROM sensors" \
  sub_code "SELECT substring(note, code, 1) FROM sensors" \
  trim_note "SELECT trim(note) FROM sensors" \
  trim_qualified_note "SELECT trim(s.note) FROM sensors AS s" \
  trim_location "SELECT trim(location) FROM sensors" \
  trim_tag "SELECT trim(tag) FROM sensors" \
  trim_ch "SELECT trim(ch) FROM sensors" \
  trim_spaces "SELECT trim('  BETA  ') FROM sensors LIMIT 1" \
  trim_inner "SELECT trim(' a b ') FROM sensors LIMIT 1" \
  trim_beta "SELECT trim('βeta') FROM sensors LIMIT 1" \
  trim_empty "SELECT trim('') FROM sensors LIMIT 1" \
  trim_null "SELECT trim(null) FROM sensors LIMIT 1" \
  trim_blank "SELECT trim('  ') FROM sensors LIMIT 1" \
  trim_tab $'SELECT trim(\'\t ab \t\') FROM sensors LIMIT 1' \
  trim_case "SELECT TRIM(NOTE) FROM sensors" \
  trim_order "SELECT trim(note) FROM sensors ORDER BY trim(note)" \
  trim_with_id "SELECT id, trim(note) FROM sensors ORDER BY trim(note)" \
  trim_where_empty "SELECT trim(note) FROM sensors WHERE note = ''" \
  trim_limit_zero "SELECT trim(note) FROM sensors LIMIT 0" \
  ltrim_spaces "SELECT ltrim('  a b  ') FROM sensors LIMIT 1" \
  rtrim_spaces "SELECT rtrim('  a b  ') FROM sensors LIMIT 1" \
  ltrim_blank "SELECT ltrim('  ') FROM sensors LIMIT 1" \
  rtrim_null "SELECT rtrim(null) FROM sensors LIMIT 1" \
  rtrim_tab $'SELECT rtrim(\'\t ab \') FROM sensors LIMIT 1' \
  ltrim_note "SELECT ltrim(note) FROM sensors" \
  ltrim_qualified_note "SELECT ltrim(s.note) FROM sensors AS s" \
  rtrim_note "SELECT rtrim(note) FROM sensors" \
  rtrim_qualified_note "SELECT rtrim(s.note) FROM sensors AS s" \
  ltrim_location "SELECT ltrim(location) FROM sensors" \
  rtrim_tag "SELECT rtrim(tag) FROM sensors" \
  ltrim_ch "SELECT ltrim(ch) FROM sensors" \
  ltrim_case "SELECT LTRIM(NOTE) FROM sensors" \
  ltrim_order "SELECT ltrim(note) FROM sensors ORDER BY ltrim(note)" \
  rtrim_with_id "SELECT id, rtrim(note) FROM sensors ORDER BY rtrim(note)" \
  ltrim_where_empty "SELECT ltrim(note) FROM sensors WHERE note = ''" \
  rtrim_limit_zero "SELECT rtrim(note) FROM sensors LIMIT 0" \
  rep_note "SELECT replace(note, 'a', 'X') FROM sensors" \
  rep_qualified_note "SELECT replace(s.note, 'a', 'A') FROM sensors AS s" \
  rep_drop "SELECT replace(note, 'ta', '') FROM sensors" \
  rep_beta "SELECT replace('βeta', 'β', 'B') FROM sensors LIMIT 1" \
  rep_null "SELECT replace(null, 'a', 'b') FROM sensors LIMIT 1" \
  rep_null_old "SELECT replace('ab', null, 'c') FROM sensors LIMIT 1" \
  rep_null_new "SELECT replace('ab', 'a', null) FROM sensors LIMIT 1" \
  rep_empty "SELECT replace('', 'a', 'b') FROM sensors LIMIT 1" \
  rep_grow "SELECT replace('aaa', 'a', 'bb') FROM sensors LIMIT 1" \
  rep_overlap "SELECT replace('aaa', 'aa', 'b') FROM sensors LIMIT 1" \
  rep_empty_old "SELECT replace('abc', '', 'x') FROM sensors LIMIT 1" \
  rep_case "SELECT REPLACE(NOTE, 'a', 'A') FROM sensors" \
  rep_order "SELECT replace(note, 'a', 'X') FROM sensors ORDER BY replace(note, 'a', 'X')" \
  rep_with_id "SELECT id, replace(note, 'a', 'X') FROM sensors ORDER BY replace(note, 'a', 'X')" \
  rep_where_empty "SELECT replace(note, 'a', 'X') FROM sensors WHERE note = ''" \
  rep_limit_zero "SELECT replace(note, 'a', 'X') FROM sensors LIMIT 0" \
  rep_symbol "SELECT replace(note, 'a', location) FROM sensors" \
  rep_const_symbol "SELECT replace('ab', location, 'x') FROM sensors" \
  rep_empty_value "SELECT replace('', location, 'x') FROM sensors" \
  rep_tag "SELECT replace(tag, '0', 'x') FROM sensors" \
  sw_note "SELECT starts_with(note, 'a') FROM sensors" \
  sw_qualified_note "SELECT starts_with(s.note, 'a'), starts_with(s.note, '') FROM sensors AS s" \
  sw_beta "SELECT starts_with(note, 'β') FROM sensors" \
  sw_empty "SELECT starts_with(note, '') FROM sensors" \
  sw_null_prefix "SELECT starts_with(note, null) FROM sensors" \
  sw_null "SELECT starts_with(null, 'a') FROM sensors LIMIT 1" \
  sw_empty_text "SELECT starts_with('', 'a') FROM sensors LIMIT 1" \
  sw_prefix "SELECT starts_with('alpha', 'alp') FROM sensors LIMIT 1" \
  sw_long "SELECT starts_with('alpha', 'alphaextra') FROM sensors LIMIT 1" \
  sw_case_fold "SELECT starts_with('Alpha', 'a') FROM sensors LIMIT 1" \
  sw_case "SELECT STARTS_WITH(NOTE, 'a') FROM sensors" \
  sw_order "SELECT starts_with(note, 'a') FROM sensors ORDER BY starts_with(note, 'a')" \
  sw_with_id "SELECT id, starts_with(note, 'a') FROM sensors ORDER BY starts_with(note, 'a')" \
  sw_where "SELECT starts_with(note, '') FROM sensors WHERE note = ''" \
  sw_limit_zero "SELECT starts_with(note, 'a') FROM sensors LIMIT 0" \
  sw_ch "SELECT starts_with(ch, 'A') FROM sensors" \
  sw_tag "SELECT starts_with(tag, '0') FROM sensors" \
  sw_location "SELECT starts_with(location, '東') FROM sensors" \
  sp_note "SELECT strpos(note, 'a') FROM sensors" \
  sp_qualified_note "SELECT strpos(s.note, 'a'), strpos(s.note, '') FROM sensors AS s" \
  sp_ph "SELECT strpos(note, 'ph') FROM sensors" \
  sp_miss "SELECT strpos(note, 'z') FROM sensors" \
  sp_empty "SELECT strpos(note, '') FROM sensors" \
  sp_null_needle "SELECT strpos(note, null) FROM sensors" \
  sp_null "SELECT strpos(null, 'a') FROM sensors LIMIT 1" \
  sp_empty_text "SELECT strpos('', 'a') FROM sensors LIMIT 1" \
  sp_beta "SELECT strpos('βeta', 'β') FROM sensors LIMIT 1" \
  sp_overlap "SELECT strpos('aaa', 'aa') FROM sensors LIMIT 1" \
  sp_case "SELECT STRPOS(NOTE, 'a') FROM sensors" \
  sp_order "SELECT strpos(note, 'a') FROM sensors ORDER BY strpos(note, 'a')" \
  sp_with_id "SELECT id, strpos(note, 'a') FROM sensors ORDER BY strpos(note, 'a')" \
  sp_where "SELECT strpos(note, 'a') FROM sensors WHERE note = ''" \
  sp_limit_zero "SELECT strpos(note, 'a') FROM sensors LIMIT 0" \
  sp_symbol "SELECT strpos(note, location) FROM sensors" \
  sp_tag "SELECT strpos(tag, '0') FROM sensors" \
  sp_ch "SELECT strpos(ch, 'A') FROM sensors" \
  sp_position "SELECT position(note, 'a') FROM sensors" \
  sp_qualified_position "SELECT position(s.note, 'a'), position(s.note, '') FROM sensors AS s" \
  part_note "SELECT split_part(note, 'a', 1) FROM sensors" \
  part_qualified_note "SELECT split_part(s.note, 'a', 1), split_part(s.note, 'a', 2) FROM sensors AS s" \
  part_second "SELECT split_part(note, 'a', 2) FROM sensors" \
  part_third "SELECT split_part(note, 'a', 3) FROM sensors" \
  part_dash "SELECT split_part('a-b-c', '-', 2) FROM sensors LIMIT 1" \
  part_last "SELECT split_part('a-b-c', '-', -1) FROM sensors LIMIT 1" \
  part_past "SELECT split_part('a-b-c', '-', 4) FROM sensors LIMIT 1" \
  part_double "SELECT split_part('a--b', '-', 2) FROM sensors LIMIT 1" \
  part_empty_delim "SELECT split_part(note, '', 1) FROM sensors" \
  part_empty_neg "SELECT split_part('abc', '', -1) FROM sensors LIMIT 1" \
  part_null "SELECT split_part(null, 'a', 1) FROM sensors LIMIT 1" \
  part_null_delim "SELECT split_part('ab', null, 1) FROM sensors LIMIT 1" \
  part_null_index "SELECT split_part(note, 'a', null) FROM sensors" \
  part_case "SELECT SPLIT_PART(NOTE, 'a', 1) FROM sensors" \
  part_order "SELECT split_part(note, 'a', 1) FROM sensors ORDER BY split_part(note, 'a', 1)" \
  part_with_id "SELECT id, split_part(note, 'a', 1) FROM sensors ORDER BY split_part(note, 'a', 1)" \
  part_where "SELECT split_part(note, 'a', 1) FROM sensors WHERE note = ''" \
  part_limit_zero "SELECT split_part(note, 'a', 1) FROM sensors LIMIT 0" \
  tl_note "SELECT to_lowercase(note) FROM sensors" \
  tu_note "SELECT to_uppercase(note) FROM sensors" \
  tu_beta "SELECT to_uppercase('β') FROM sensors LIMIT 1" \
  tl_case "SELECT TO_LOWERCASE(NOTE) FROM sensors" \
  tl_order "SELECT to_lowercase(note) FROM sensors ORDER BY to_lowercase(note)" \
  tu_order "SELECT to_uppercase(note) FROM sensors ORDER BY to_uppercase(note)" \
  tl_with_id "SELECT id, to_lowercase(note) FROM sensors ORDER BY to_lowercase(note)" \
  tl_null "SELECT to_lowercase(null) FROM sensors LIMIT 1" \
  tl_where "SELECT to_lowercase(note) FROM sensors WHERE note = ''" \
  tl_limit_zero "SELECT to_lowercase(note) FROM sensors LIMIT 0" \
  tu_ch "SELECT to_uppercase(ch) FROM sensors" \
  tu_tag "SELECT to_uppercase(tag) FROM sensors" \
  lp_qualified_note "SELECT lpad(s.note, 5, '_') FROM sensors AS s" \
  lp_note "SELECT lpad(note, 6, 'x') FROM sensors" \
  rp_qualified_note "SELECT rpad(s.note, 5, '_') FROM sensors AS s" \
  rp_note "SELECT rpad(note, 6, 'x') FROM sensors" \
  lp_fill "SELECT lpad('ab', 5, 'xy') FROM sensors LIMIT 1" \
  lp_cut "SELECT lpad('abc', 2, 'x') FROM sensors LIMIT 1" \
  rp_cut "SELECT rpad('abc', 2, 'x') FROM sensors LIMIT 1" \
  lp_zero "SELECT lpad('ab', 0, 'x') FROM sensors LIMIT 1" \
  lp_neg "SELECT lpad('ab', -1, 'x') FROM sensors LIMIT 1" \
  lp_null "SELECT lpad(null, 3, 'x') FROM sensors LIMIT 1" \
  lp_null_len "SELECT lpad('ab', null, 'x') FROM sensors LIMIT 1" \
  lp_null_fill "SELECT lpad('ab', 3, null) FROM sensors LIMIT 1" \
  lp_empty_fill "SELECT lpad('ab', 3, '') FROM sensors LIMIT 1" \
  lp_spaces "SELECT lpad(note, 3) FROM sensors" \
  rp_spaces "SELECT rpad(note, 3) FROM sensors" \
  lp_flags "SELECT lpad(note, flags, 'x') FROM sensors" \
  lp_byte "SELECT lpad(note, b) FROM sensors" \
  lp_ch "SELECT lpad(ch, 3, 'x') FROM sensors" \
  lp_symbol "SELECT lpad(note, 6, location) FROM sensors" \
  lp_case "SELECT LPAD(NOTE, 6, 'x') FROM sensors" \
  rp_order "SELECT rpad(note, 6, 'x') FROM sensors ORDER BY rpad(note, 6, 'x')" \
  lp_limit_zero "SELECT lpad(note, 6, 'x') FROM sensors LIMIT 0" \
  qi_note "SELECT quote_ident(note) FROM sensors" \
  qi_qualified_note "SELECT quote_ident(s.note) FROM sensors AS s" \
  qi_quote "SELECT quote_ident('a\"b') FROM sensors LIMIT 1" \
  qi_space "SELECT quote_ident('a b') FROM sensors LIMIT 1" \
  qi_dash "SELECT quote_ident('a-b') FROM sensors LIMIT 1" \
  qi_case_text "SELECT quote_ident('Alpha') FROM sensors LIMIT 1" \
  qi_dollar "SELECT quote_ident('a\$b') FROM sensors LIMIT 1" \
  qi_digit "SELECT quote_ident('1a') FROM sensors LIMIT 1" \
  qi_null "SELECT quote_ident(null) FROM sensors LIMIT 1" \
  qi_empty "SELECT quote_ident('') FROM sensors LIMIT 1" \
  qi_ch "SELECT quote_ident(ch) FROM sensors" \
  qi_tag "SELECT quote_ident(tag) FROM sensors" \
  qi_case "SELECT QUOTE_IDENT(NOTE) FROM sensors" \
  qi_order "SELECT quote_ident(note) FROM sensors ORDER BY quote_ident(note)" \
  qi_with_id "SELECT id, quote_ident(note) FROM sensors ORDER BY quote_ident(note)" \
  qi_where "SELECT quote_ident(note) FROM sensors WHERE note = ''" \
  qi_limit_zero "SELECT quote_ident(note) FROM sensors LIMIT 0" \
  lb_note "SELECT length_bytes(note) FROM sensors" \
  lb_tag "SELECT length_bytes(tag) FROM sensors" \
  lb_beta "SELECT length_bytes('β') FROM sensors LIMIT 1" \
  lb_tokyo "SELECT length_bytes('東京') FROM sensors LIMIT 1" \
  lb_null "SELECT length_bytes(null) FROM sensors LIMIT 1" \
  lb_empty "SELECT length_bytes('') FROM sensors LIMIT 1" \
  lb_ch "SELECT length_bytes(ch) FROM sensors" \
  lb_case "SELECT LENGTH_BYTES(NOTE) FROM sensors" \
  lb_order "SELECT length_bytes(note) FROM sensors ORDER BY length_bytes(note)" \
  lb_with_id "SELECT id, length_bytes(note) FROM sensors ORDER BY length_bytes(note)" \
  lb_where "SELECT length_bytes(note) FROM sensors WHERE note = ''" \
  lb_limit_zero "SELECT length_bytes(note) FROM sensors LIMIT 0" \
  sz_id "SELECT size_pretty(id) FROM sensors" \
  sz_qualified_id "SELECT size_pretty(s.id) FROM sensors AS s" \
  sz_zero "SELECT size_pretty(0) FROM sensors LIMIT 1" \
  sz_kib "SELECT size_pretty(1024) FROM sensors LIMIT 1" \
  sz_round "SELECT size_pretty(1500) FROM sensors LIMIT 1" \
  sz_mib "SELECT size_pretty(1048576) FROM sensors LIMIT 1" \
  sz_byte "SELECT size_pretty(1023) FROM sensors LIMIT 1" \
  sz_neg "SELECT size_pretty(-1024) FROM sensors LIMIT 1" \
  sz_max "SELECT size_pretty(9223372036854775807) FROM sensors LIMIT 1" \
  sz_null "SELECT size_pretty(null) FROM sensors LIMIT 1" \
  sz_flags "SELECT size_pretty(flags) FROM sensors" \
  sz_byte_col "SELECT size_pretty(b) FROM sensors" \
  sz_code "SELECT size_pretty(code) FROM sensors" \
  sz_case "SELECT SIZE_PRETTY(ID) FROM sensors" \
  sz_order "SELECT size_pretty(id) FROM sensors ORDER BY size_pretty(id)" \
  sz_with_id "SELECT id, size_pretty(id) FROM sensors ORDER BY size_pretty(id)" \
  sz_where "SELECT size_pretty(id) FROM sensors WHERE id = 1" \
  sz_limit_zero "SELECT size_pretty(id) FROM sensors LIMIT 0" \
  abs_id "SELECT abs(id) FROM sensors" \
  abs_qualified_id "SELECT abs(s.id) FROM sensors AS s" \
  abs_reading "SELECT abs(reading) FROM sensors" \
  abs_score "SELECT abs(score) FROM sensors" \
  abs_byte "SELECT abs(b) FROM sensors" \
  abs_code "SELECT abs(code) FROM sensors" \
  abs_flags "SELECT abs(flags) FROM sensors" \
  abs_neg "SELECT abs(-1.5) FROM sensors LIMIT 1" \
  abs_int "SELECT abs(-1) FROM sensors LIMIT 1" \
  abs_null "SELECT abs(null) FROM sensors LIMIT 1" \
  abs_case "SELECT ABS(ID) FROM sensors" \
  abs_order "SELECT abs(id) FROM sensors ORDER BY abs(id)" \
  abs_with_id "SELECT id, abs(id) FROM sensors ORDER BY abs(id)" \
  abs_reading_order "SELECT abs(reading) FROM sensors ORDER BY abs(reading)" \
  abs_where "SELECT abs(id) FROM sensors WHERE id = -1" \
  abs_limit_zero "SELECT abs(id) FROM sensors LIMIT 0" \
  rd_reading "SELECT round(reading) FROM sensors" \
  rd_qualified_reading "SELECT round(s.reading) FROM sensors AS s" \
  rd_score "SELECT round(score) FROM sensors" \
  rd_id "SELECT round(id) FROM sensors" \
  rd_flags "SELECT round(flags) FROM sensors" \
  rd_byte "SELECT round(b) FROM sensors" \
  rd_half "SELECT round(1.5) FROM sensors LIMIT 1" \
  rd_half2 "SELECT round(2.5) FROM sensors LIMIT 1" \
  rd_neg "SELECT round(-1.5) FROM sensors LIMIT 1" \
  rd_scale "SELECT round(reading, 1) FROM sensors" \
  rd_quarter "SELECT round(1.25, 1) FROM sensors LIMIT 1" \
  rd_neg_scale "SELECT round(-1.25, 1) FROM sensors LIMIT 1" \
  rd_tens "SELECT round(15, -1) FROM sensors LIMIT 1" \
  rd_null "SELECT round(null) FROM sensors LIMIT 1" \
  rd_null_scale "SELECT round(reading, null) FROM sensors" \
  rd_far "SELECT round(1.5, 20) FROM sensors LIMIT 1" \
  rd_case "SELECT ROUND(READING) FROM sensors" \
  rd_order "SELECT round(id) FROM sensors ORDER BY round(id)" \
  rd_with_id "SELECT id, round(id) FROM sensors ORDER BY round(id)" \
  rd_where "SELECT round(id) FROM sensors WHERE id = -1" \
  rd_limit_zero "SELECT round(id) FROM sensors LIMIT 0" \
  fl_reading "SELECT floor(reading) FROM sensors" \
  fl_qualified_reading "SELECT floor(s.reading) FROM sensors AS s ORDER BY s.ts" \
  fl_score "SELECT floor(score) FROM sensors" \
  fl_id "SELECT floor(id) FROM sensors" \
  fl_flags "SELECT floor(flags) FROM sensors" \
  fl_byte "SELECT floor(b) FROM sensors" \
  fl_code "SELECT floor(code) FROM sensors" \
  fl_half "SELECT floor(1.5) FROM sensors LIMIT 1" \
  fl_neg "SELECT floor(-1.5) FROM sensors LIMIT 1" \
  fl_one "SELECT floor(1) FROM sensors LIMIT 1" \
  fl_long "SELECT floor(3000000000) FROM sensors LIMIT 1" \
  fl_null "SELECT floor(null) FROM sensors LIMIT 1" \
  fl_case "SELECT FLOOR(READING) FROM sensors" \
  fl_order "SELECT floor(id) FROM sensors ORDER BY floor(id)" \
  fl_score_order "SELECT floor(score) FROM sensors ORDER BY floor(score)" \
  fl_reading_order "SELECT floor(reading) FROM sensors ORDER BY floor(reading)" \
  fl_with_id "SELECT id, floor(id) FROM sensors ORDER BY floor(id)" \
  fl_where "SELECT floor(id) FROM sensors WHERE id = -1" \
  fl_limit_zero "SELECT floor(id) FROM sensors LIMIT 0" \
  ce_reading "SELECT ceil(reading) FROM sensors" \
  ce_qualified_reading "SELECT ceil(s.reading) FROM sensors AS s ORDER BY s.ts" \
  ce_score "SELECT ceil(score) FROM sensors" \
  ce_id "SELECT ceil(id) FROM sensors" \
  ce_flags "SELECT ceil(flags) FROM sensors" \
  ce_byte "SELECT ceil(b) FROM sensors" \
  ce_code "SELECT ceil(code) FROM sensors" \
  ce_half "SELECT ceil(1.5) FROM sensors LIMIT 1" \
  ce_neg "SELECT ceil(-1.5) FROM sensors LIMIT 1" \
  ce_one "SELECT ceil(1) FROM sensors LIMIT 1" \
  ce_long "SELECT ceil(3000000000) FROM sensors LIMIT 1" \
  ce_null "SELECT ceil(null) FROM sensors LIMIT 1" \
  ce_case "SELECT CEIL(READING) FROM sensors" \
  ce_alias "SELECT ceiling(reading) FROM sensors" \
  ce_order "SELECT ceil(id) FROM sensors ORDER BY ceil(id)" \
  ce_score_order "SELECT ceil(score) FROM sensors ORDER BY ceil(score)" \
  ce_reading_order "SELECT ceil(reading) FROM sensors ORDER BY ceil(reading)" \
  ce_with_id "SELECT id, ceil(id) FROM sensors ORDER BY ceil(id)" \
  ce_where "SELECT ceil(id) FROM sensors WHERE id = -1" \
  ce_limit_zero "SELECT ceil(id) FROM sensors LIMIT 0" \
  sg_reading "SELECT sign(reading) FROM sensors" \
  sg_qualified_reading "SELECT sign(s.reading) FROM sensors AS s ORDER BY s.ts" \
  sg_score "SELECT sign(score) FROM sensors" \
  sg_id "SELECT sign(id) FROM sensors" \
  sg_flags "SELECT sign(flags) FROM sensors" \
  sg_byte "SELECT sign(b) FROM sensors" \
  sg_code "SELECT sign(code) FROM sensors" \
  sg_neg "SELECT sign(-1.5) FROM sensors LIMIT 1" \
  sg_negzero "SELECT sign(-0.0) FROM sensors LIMIT 1" \
  sg_zero "SELECT sign(0) FROM sensors LIMIT 1" \
  sg_one "SELECT sign(1) FROM sensors LIMIT 1" \
  sg_long "SELECT sign(3000000000) FROM sensors LIMIT 1" \
  sg_null "SELECT sign(null) FROM sensors LIMIT 1" \
  sg_case "SELECT SIGN(READING) FROM sensors" \
  sg_order "SELECT sign(id) FROM sensors ORDER BY sign(id)" \
  sg_score_order "SELECT sign(score) FROM sensors ORDER BY sign(score)" \
  sg_reading_order "SELECT sign(reading) FROM sensors ORDER BY sign(reading)" \
  sg_with_id "SELECT id, sign(id) FROM sensors ORDER BY sign(id)" \
  sg_where "SELECT sign(id) FROM sensors WHERE id = -1" \
  sg_limit_zero "SELECT sign(id) FROM sensors LIMIT 0" \
  sq_reading "SELECT sqrt(reading) FROM sensors" \
  sq_qualified_reading "SELECT sqrt(s.reading) FROM sensors AS s ORDER BY s.ts" \
  sq_score "SELECT sqrt(score) FROM sensors" \
  sq_id "SELECT sqrt(id) FROM sensors" \
  sq_flags "SELECT sqrt(flags) FROM sensors" \
  sq_byte "SELECT sqrt(b) FROM sensors" \
  sq_code "SELECT sqrt(code) FROM sensors" \
  sq_four "SELECT sqrt(4) FROM sensors LIMIT 1" \
  sq_neg "SELECT sqrt(-1) FROM sensors LIMIT 1" \
  sq_null "SELECT sqrt(null) FROM sensors LIMIT 1" \
  sq_case "SELECT SQRT(READING) FROM sensors" \
  sq_order "SELECT sqrt(id) FROM sensors ORDER BY sqrt(id)" \
  sq_reading_order "SELECT sqrt(reading) FROM sensors ORDER BY sqrt(reading)" \
  sq_with_id "SELECT id, sqrt(id) FROM sensors ORDER BY sqrt(id)" \
  sq_where "SELECT sqrt(id) FROM sensors WHERE id = 1" \
  sq_limit_zero "SELECT sqrt(id) FROM sensors LIMIT 0" \
  pw_reading "SELECT power(reading, 2) FROM sensors" \
  pw_qualified_reading "SELECT power(s.reading, 2) FROM sensors AS s ORDER BY s.ts" \
  pw_score "SELECT power(score, 2) FROM sensors" \
  pw_id "SELECT power(id, 2) FROM sensors" \
  pw_flags "SELECT power(flags, 2) FROM sensors" \
  pw_byte "SELECT power(b, 2) FROM sensors" \
  pw_code "SELECT power(code, 2) FROM sensors" \
  pw_neg "SELECT power(-2, 3) FROM sensors LIMIT 1" \
  pw_root "SELECT power(4, 0.5) FROM sensors LIMIT 1" \
  pw_imag "SELECT power(-2, 0.5) FROM sensors LIMIT 1" \
  pw_zero "SELECT power(0, 0) FROM sensors LIMIT 1" \
  pw_inv "SELECT power(0, -1) FROM sensors LIMIT 1" \
  pw_negzero "SELECT power(-0.0, 1) FROM sensors LIMIT 1" \
  pw_null_base "SELECT power(null, 0) FROM sensors LIMIT 1" \
  pw_null_exp "SELECT power(reading, null) FROM sensors" \
  pw_cols "SELECT power(reading, id) FROM sensors" \
  pw_flags_exp "SELECT power(reading, flags) FROM sensors" \
  pw_case "SELECT POWER(READING, 2) FROM sensors" \
  pw_order "SELECT power(id, 2) FROM sensors ORDER BY power(id, 2)" \
  pw_with_id "SELECT id, power(id, 2) FROM sensors ORDER BY power(id, 2)" \
  pw_where "SELECT power(id, 2) FROM sensors WHERE id = -1" \
  pw_limit_zero "SELECT power(id, 2) FROM sensors LIMIT 0" \
  ln_reading "SELECT ln(reading) FROM sensors" \
  ln_qualified_reading "SELECT ln(s.reading) FROM sensors AS s ORDER BY s.ts" \
  ln_score "SELECT ln(score) FROM sensors" \
  ln_id "SELECT ln(id) FROM sensors" \
  ln_flags "SELECT ln(flags) FROM sensors" \
  ln_byte "SELECT ln(b) FROM sensors" \
  ln_code "SELECT ln(code) FROM sensors" \
  ln_one "SELECT ln(1) FROM sensors LIMIT 1" \
  ln_zero "SELECT ln(0) FROM sensors LIMIT 1" \
  ln_neg "SELECT ln(-1) FROM sensors LIMIT 1" \
  ln_null "SELECT ln(null) FROM sensors LIMIT 1" \
  ln_case "SELECT LN(READING) FROM sensors" \
  ln_order "SELECT ln(id) FROM sensors ORDER BY ln(id)" \
  ln_reading_order "SELECT ln(reading) FROM sensors ORDER BY ln(reading)" \
  ln_with_id "SELECT id, ln(id) FROM sensors ORDER BY ln(id)" \
  ln_where "SELECT ln(id) FROM sensors WHERE id = 1" \
  ln_limit_zero "SELECT ln(id) FROM sensors LIMIT 0" \
  lg_reading "SELECT log(reading) FROM sensors" \
  lg_qualified_reading "SELECT log(s.reading) FROM sensors AS s ORDER BY s.ts" \
  lg_score "SELECT log(score) FROM sensors" \
  lg_id "SELECT log(id) FROM sensors" \
  lg_flags "SELECT log(flags) FROM sensors" \
  lg_byte "SELECT log(b) FROM sensors" \
  lg_code "SELECT log(code) FROM sensors" \
  lg_ten "SELECT log(10) FROM sensors LIMIT 1" \
  lg_zero "SELECT log(0) FROM sensors LIMIT 1" \
  lg_neg "SELECT log(-1) FROM sensors LIMIT 1" \
  lg_null "SELECT log(null) FROM sensors LIMIT 1" \
  lg_case "SELECT LOG(READING) FROM sensors" \
  lg_order "SELECT log(id) FROM sensors ORDER BY log(id)" \
  lg_reading_order "SELECT log(reading) FROM sensors ORDER BY log(reading)" \
  lg_with_id "SELECT id, log(id) FROM sensors ORDER BY log(id)" \
  lg_where "SELECT log(id) FROM sensors WHERE id = 1" \
  lg_limit_zero "SELECT log(id) FROM sensors LIMIT 0" \
  ex_reading "SELECT exp(reading) FROM sensors" \
  ex_qualified_reading "SELECT exp(s.reading) FROM sensors AS s ORDER BY s.ts" \
  ex_score "SELECT exp(score) FROM sensors" \
  ex_id "SELECT exp(id) FROM sensors" \
  ex_flags "SELECT exp(flags) FROM sensors" \
  ex_byte "SELECT exp(b) FROM sensors" \
  ex_one "SELECT exp(1) FROM sensors LIMIT 1" \
  ex_zero "SELECT exp(0) FROM sensors LIMIT 1" \
  ex_neg "SELECT exp(-1) FROM sensors LIMIT 1" \
  ex_negzero "SELECT exp(-0.0) FROM sensors LIMIT 1" \
  ex_big "SELECT exp(1000) FROM sensors LIMIT 1" \
  ex_null "SELECT exp(null) FROM sensors LIMIT 1" \
  ex_case "SELECT EXP(READING) FROM sensors" \
  ex_order "SELECT exp(id) FROM sensors ORDER BY exp(id)" \
  ex_reading_order "SELECT exp(reading) FROM sensors ORDER BY exp(reading)" \
  ex_with_id "SELECT id, exp(id) FROM sensors ORDER BY exp(id)" \
  ex_where "SELECT exp(id) FROM sensors WHERE id = -1" \
  ex_limit_zero "SELECT exp(id) FROM sensors LIMIT 0" \
  pi_one "SELECT pi() FROM sensors LIMIT 1" \
  pi_all "SELECT pi() FROM sensors" \
  pi_case "SELECT PI() FROM sensors" \
  pi_with_id "SELECT id, pi() FROM sensors ORDER BY id" \
  pi_where "SELECT pi() FROM sensors WHERE id = 1" \
  pi_order "SELECT pi() FROM sensors ORDER BY pi()" \
  pi_limit_zero "SELECT pi() FROM sensors LIMIT 0" \
  ls_qualified_reading_score "SELECT least(s.reading, s.score) FROM sensors AS s" \
  gt_qualified_reading_score "SELECT greatest(s.reading, s.score) FROM sensors AS s" \
  gt_id_flags "SELECT greatest(id, flags) FROM sensors" \
  gt_reading_score "SELECT greatest(reading, score) FROM sensors" \
  gt_code_byte "SELECT greatest(code, b) FROM sensors" \
  gt_id "SELECT greatest(id) FROM sensors" \
  gt_three "SELECT greatest(id, flags, reading) FROM sensors" \
  gt_null_id "SELECT greatest(null, id) FROM sensors" \
  gt_nulls "SELECT greatest(null, null) FROM sensors LIMIT 1" \
  gt_negzero "SELECT greatest(-0.0, 0.0) FROM sensors LIMIT 1" \
  gt_poszero "SELECT greatest(0.0, -0.0) FROM sensors LIMIT 1" \
  gt_neg "SELECT greatest(-1.5, -0.0) FROM sensors LIMIT 1" \
  gt_code_one "SELECT greatest(code, 1) FROM sensors" \
  gt_double_lit "SELECT greatest(1.5, 2) FROM sensors LIMIT 1" \
  gt_long_lit "SELECT greatest(3000000000, 1) FROM sensors LIMIT 1" \
  gt_score_one "SELECT greatest(score, 1) FROM sensors" \
  gt_mix "SELECT greatest(b, code, flags) FROM sensors" \
  gt_case "SELECT GREATEST(ID, FLAGS) FROM sensors" \
  gt_order "SELECT greatest(id, flags) FROM sensors ORDER BY greatest(id, flags)" \
  gt_reading_order "SELECT greatest(reading) FROM sensors ORDER BY greatest(reading)" \
  gt_score_order "SELECT greatest(score) FROM sensors ORDER BY greatest(score)" \
  gt_flags_order "SELECT greatest(flags) FROM sensors ORDER BY greatest(flags)" \
  gt_where "SELECT greatest(id, flags) FROM sensors WHERE id = -1" \
  gt_limit_zero "SELECT greatest(id, flags) FROM sensors LIMIT 0" \
  ls_id_flags "SELECT least(id, flags) FROM sensors" \
  ls_reading_score "SELECT least(reading, score) FROM sensors" \
  ls_code_byte "SELECT least(code, b) FROM sensors" \
  ls_id "SELECT least(id) FROM sensors" \
  ls_three "SELECT least(id, flags, reading) FROM sensors" \
  ls_null_id "SELECT least(null, id) FROM sensors" \
  ls_nulls "SELECT least(null, null) FROM sensors LIMIT 1" \
  ls_negzero "SELECT least(-0.0, 0.0) FROM sensors LIMIT 1" \
  ls_poszero "SELECT least(0.0, -0.0) FROM sensors LIMIT 1" \
  ls_neg "SELECT least(-1.5, -0.0) FROM sensors LIMIT 1" \
  ls_code_one "SELECT least(code, 1) FROM sensors" \
  ls_double_lit "SELECT least(1.5, 2) FROM sensors LIMIT 1" \
  ls_long_lit "SELECT least(3000000000, 1) FROM sensors LIMIT 1" \
  ls_score_one "SELECT least(score, 1) FROM sensors" \
  ls_mix "SELECT least(b, code, flags) FROM sensors" \
  ls_flags_zero "SELECT least(flags, 0) FROM sensors" \
  ls_id_ten "SELECT least(id, 10) FROM sensors" \
  ls_case "SELECT LEAST(ID, FLAGS) FROM sensors" \
  ls_order "SELECT least(id, flags) FROM sensors ORDER BY least(id, flags)" \
  ls_reading_order "SELECT least(reading) FROM sensors ORDER BY least(reading)" \
  ls_score_order "SELECT least(score) FROM sensors ORDER BY least(score)" \
  ls_flags_order "SELECT least(flags) FROM sensors ORDER BY least(flags)" \
  ls_where "SELECT least(id, flags) FROM sensors WHERE id = -1" \
  ls_limit_zero "SELECT least(id, flags) FROM sensors LIMIT 0" \
  rdn_qualified_reading "SELECT round_down(s.reading, 1) FROM sensors AS s" \
  rdn_reading "SELECT round_down(reading, 0) FROM sensors" \
  rdn_reading_scale "SELECT round_down(reading, 1) FROM sensors" \
  rdn_score "SELECT round_down(score, 0) FROM sensors" \
  rdn_score_scale "SELECT round_down(score, 1) FROM sensors" \
  rdn_half "SELECT round_down(1.5, 0) FROM sensors LIMIT 1" \
  rdn_neg_half "SELECT round_down(-1.5, 0) FROM sensors LIMIT 1" \
  rdn_neg "SELECT round_down(-1.29, 1) FROM sensors LIMIT 1" \
  rdn_pos "SELECT round_down(1.29, 1) FROM sensors LIMIT 1" \
  rdn_tens "SELECT round_down(15, -1) FROM sensors LIMIT 1" \
  rdn_neg_tens "SELECT round_down(-15, -1) FROM sensors LIMIT 1" \
  rdn_negzero "SELECT round_down(-0.0, 1) FROM sensors LIMIT 1" \
  rdn_scale16 "SELECT round_down(1.29, 16) FROM sensors LIMIT 1" \
  rdn_null_scale "SELECT round_down(reading, null) FROM sensors" \
  rdn_scale_out "SELECT round_down(reading, 20) FROM sensors" \
  rdn_null "SELECT round_down(null, 1) FROM sensors LIMIT 1" \
  rdn_id "SELECT round_down(id, 0) FROM sensors" \
  rdn_code "SELECT round_down(code, 0) FROM sensors" \
  rdn_case "SELECT ROUND_DOWN(READING, 0) FROM sensors" \
  rdn_flags "SELECT round_down(reading, flags) FROM sensors" \
  rdn_order "SELECT round_down(reading, 1) FROM sensors ORDER BY round_down(reading, 1)" \
  rdn_where "SELECT round_down(id, 0) FROM sensors WHERE id = -1" \
  rdn_limit_zero "SELECT round_down(id, 0) FROM sensors LIMIT 0" \
  rup_qualified_reading "SELECT round_up(s.reading, 1) FROM sensors AS s" \
  rup_reading "SELECT round_up(reading, 0) FROM sensors" \
  rup_reading_scale "SELECT round_up(reading, 1) FROM sensors" \
  rup_score "SELECT round_up(score, 0) FROM sensors" \
  rup_score_scale "SELECT round_up(score, 1) FROM sensors" \
  rup_half "SELECT round_up(1.5, 0) FROM sensors LIMIT 1" \
  rup_neg_half "SELECT round_up(-1.5, 0) FROM sensors LIMIT 1" \
  rup_neg "SELECT round_up(-1.21, 1) FROM sensors LIMIT 1" \
  rup_pos "SELECT round_up(1.21, 1) FROM sensors LIMIT 1" \
  rup_tens "SELECT round_up(15, -1) FROM sensors LIMIT 1" \
  rup_neg_tens "SELECT round_up(-15, -1) FROM sensors LIMIT 1" \
  rup_negzero "SELECT round_up(-0.0, 1) FROM sensors LIMIT 1" \
  rup_scale16 "SELECT round_up(1.21, 16) FROM sensors LIMIT 1" \
  rup_null_scale "SELECT round_up(reading, null) FROM sensors" \
  rup_scale_out "SELECT round_up(reading, 20) FROM sensors" \
  rup_null "SELECT round_up(null, 1) FROM sensors LIMIT 1" \
  rup_id "SELECT round_up(id, 0) FROM sensors" \
  rup_code "SELECT round_up(code, 0) FROM sensors" \
  rup_case "SELECT ROUND_UP(READING, 0) FROM sensors" \
  rup_flags "SELECT round_up(reading, flags) FROM sensors" \
  rup_order "SELECT round_up(reading, 1) FROM sensors ORDER BY round_up(reading, 1)" \
  rup_where "SELECT round_up(id, 0) FROM sensors WHERE id = -1" \
  rup_limit_zero "SELECT round_up(id, 0) FROM sensors LIMIT 0" \
  rhe_qualified_reading "SELECT round_half_even(s.reading, 1) FROM sensors AS s" \
  rhe_reading "SELECT round_half_even(reading, 0) FROM sensors" \
  rhe_reading_scale "SELECT round_half_even(reading, 1) FROM sensors" \
  rhe_score "SELECT round_half_even(score, 0) FROM sensors" \
  rhe_score_scale "SELECT round_half_even(score, 1) FROM sensors" \
  rhe_half "SELECT round_half_even(1.5, 0) FROM sensors LIMIT 1" \
  rhe_even "SELECT round_half_even(2.5, 0) FROM sensors LIMIT 1" \
  rhe_neg_half "SELECT round_half_even(-1.5, 0) FROM sensors LIMIT 1" \
  rhe_neg_even "SELECT round_half_even(-2.5, 0) FROM sensors LIMIT 1" \
  rhe_zero "SELECT round_half_even(0.0, 0) FROM sensors LIMIT 1" \
  rhe_negzero "SELECT round_half_even(-0.0, 1) FROM sensors LIMIT 1" \
  rhe_down "SELECT round_half_even(1.25, 1) FROM sensors LIMIT 1" \
  rhe_up "SELECT round_half_even(1.35, 1) FROM sensors LIMIT 1" \
  rhe_tens "SELECT round_half_even(15, -1) FROM sensors LIMIT 1" \
  rhe_neg_tens "SELECT round_half_even(-15, -1) FROM sensors LIMIT 1" \
  rhe_scale16 "SELECT round_half_even(1.25, 16) FROM sensors LIMIT 1" \
  rhe_null_scale "SELECT round_half_even(reading, null) FROM sensors" \
  rhe_scale_out "SELECT round_half_even(reading, 20) FROM sensors" \
  rhe_null "SELECT round_half_even(null, 1) FROM sensors LIMIT 1" \
  rhe_id "SELECT round_half_even(id, 0) FROM sensors" \
  rhe_code "SELECT round_half_even(code, 0) FROM sensors" \
  rhe_case "SELECT ROUND_HALF_EVEN(READING, 0) FROM sensors" \
  rhe_flags "SELECT round_half_even(reading, flags) FROM sensors" \
  rhe_order "SELECT round_half_even(reading, 0) FROM sensors ORDER BY round_half_even(reading, 0)" \
  rhe_where "SELECT round_half_even(id, 0) FROM sensors WHERE id = -1" \
  rhe_limit_zero "SELECT round_half_even(id, 0) FROM sensors LIMIT 0" \
  ca_qualified_reading_score "SELECT coalesce(s.reading, s.score) FROM sensors AS s" \
  ca_id_flags "SELECT coalesce(id, flags) FROM sensors" \
  ca_flags_id "SELECT coalesce(flags, id) FROM sensors" \
  ca_reading_score "SELECT coalesce(reading, score) FROM sensors" \
  ca_score_reading "SELECT coalesce(score, reading) FROM sensors" \
  ca_note "SELECT coalesce(note, 'x') FROM sensors" \
  ca_location "SELECT coalesce(location, note) FROM sensors" \
  ca_reading_zero "SELECT coalesce(reading, 0.0) FROM sensors" \
  ca_negzero "SELECT coalesce(-0.0, 1.0) FROM sensors LIMIT 1" \
  ca_note_null "SELECT coalesce(note, null, 'z') FROM sensors" \
  ca_case "SELECT COALESCE(NOTE, 'x') FROM sensors" \
  ca_null_id "SELECT coalesce(null, id, 0) FROM sensors" \
  ca_code "SELECT coalesce(code, 1) FROM sensors" \
  ca_byte "SELECT coalesce(b, 1) FROM sensors" \
  ca_score "SELECT coalesce(score, 1) FROM sensors" \
  ca_reading_int "SELECT coalesce(reading, 0) FROM sensors" \
  ca_code_byte "SELECT coalesce(code, b) FROM sensors" \
  ca_byte_code "SELECT coalesce(b, code) FROM sensors" \
  ca_char "SELECT coalesce(ch, 'Z') FROM sensors" \
  ca_null_code "SELECT coalesce(null, code) FROM sensors LIMIT 1" \
  ca_null_char "SELECT coalesce(null, ch) FROM sensors LIMIT 1" \
  ca_order "SELECT coalesce(id, flags) FROM sensors ORDER BY coalesce(id, flags)" \
  ca_reading_order "SELECT coalesce(reading, 0.0) FROM sensors ORDER BY coalesce(reading, 0.0)" \
  ca_text_order "SELECT coalesce(note, tag) FROM sensors ORDER BY coalesce(note, tag)" \
  ca_where "SELECT coalesce(note, 'x') FROM sensors WHERE id = 1" \
  ca_limit_zero "SELECT coalesce(id, flags) FROM sensors LIMIT 0" \
  ni_qualified_reading_score "SELECT nullif(s.reading, s.score) FROM sensors AS s" \
  ni_id "SELECT nullif(id, 1) FROM sensors" \
  ni_id_flags "SELECT nullif(id, flags) FROM sensors" \
  ni_flags "SELECT nullif(flags, 10) FROM sensors" \
  ni_reading "SELECT nullif(reading, 1.5) FROM sensors" \
  ni_reading_score "SELECT nullif(reading, score) FROM sensors" \
  ni_score "SELECT nullif(score, 1.25) FROM sensors" \
  ni_note "SELECT nullif(note, 'alpha') FROM sensors" \
  ni_empty "SELECT nullif(note, '') FROM sensors" \
  ni_location "SELECT nullif(location, 'madrid') FROM sensors" \
  ni_tag "SELECT nullif(tag, 'v1') FROM sensors" \
  ni_code "SELECT nullif(code, 7) FROM sensors" \
  ni_byte "SELECT nullif(b, 3) FROM sensors" \
  ni_char "SELECT nullif(ch, 'A') FROM sensors" \
  ni_nulls "SELECT nullif(null, null) FROM sensors LIMIT 1" \
  ni_negzero "SELECT nullif(-0.0, 0.0) FROM sensors LIMIT 1" \
  ni_reading_zero "SELECT nullif(reading, 0) FROM sensors" \
  ni_id_double "SELECT nullif(id, 1.5) FROM sensors" \
  ni_flags_id "SELECT nullif(flags, id) FROM sensors" \
  ni_one_id "SELECT nullif(1, id) FROM sensors" \
  ni_beta "SELECT nullif(ch, 'β') FROM sensors" \
  ni_note_null "SELECT nullif(note, null) FROM sensors" \
  ni_empty_lit "SELECT nullif('', '') FROM sensors LIMIT 1" \
  ni_code_byte "SELECT nullif(code, b) FROM sensors" \
  ni_score_int "SELECT nullif(score, 1) FROM sensors" \
  ni_char_text "SELECT nullif(ch, 'ab') FROM sensors" \
  ni_lit_char "SELECT nullif('A', ch) FROM sensors" \
  ni_case "SELECT NULLIF(NOTE, 'alpha') FROM sensors" \
  ni_order "SELECT nullif(id, flags) FROM sensors ORDER BY nullif(id, flags)" \
  ni_reading_order "SELECT nullif(reading, 1.5) FROM sensors ORDER BY nullif(reading, 1.5)" \
  ni_text_order "SELECT nullif(note, 'alpha') FROM sensors ORDER BY nullif(note, 'alpha')" \
  ni_where "SELECT nullif(note, 'alpha') FROM sensors WHERE id = 1" \
  ni_limit_zero "SELECT nullif(id, 1) FROM sensors LIMIT 0" \
  cs_id_int "SELECT cast(id AS INT) FROM sensors" \
  cs_id_double "SELECT cast(id AS DOUBLE) FROM sensors" \
  cs_id_short "SELECT cast(id AS SHORT) FROM sensors" \
  cs_id_byte "SELECT cast(id AS BYTE) FROM sensors" \
  cs_id_bool "SELECT cast(id AS BOOLEAN) FROM sensors" \
  cs_id_string "SELECT cast(id AS STRING) FROM sensors" \
  cs_id_timestamp "SELECT cast(id AS TIMESTAMP) FROM sensors" \
  cs_id_date "SELECT cast(id AS DATE) FROM sensors" \
  cs_id_char "SELECT cast(id AS CHAR) FROM sensors" \
  cs_flags_long "SELECT cast(flags AS LONG) FROM sensors" \
  cs_flags_bool "SELECT cast(flags AS BOOLEAN) FROM sensors" \
  cs_reading_long "SELECT cast(reading AS LONG) FROM sensors" \
  cs_reading_int "SELECT cast(reading AS INT) FROM sensors" \
  cs_reading_float "SELECT cast(reading AS FLOAT) FROM sensors" \
  cs_reading_string "SELECT cast(reading AS STRING) FROM sensors" \
  cs_score_double "SELECT cast(score AS DOUBLE) FROM sensors" \
  cs_score_string "SELECT cast(score AS STRING) FROM sensors" \
  cs_code_int "SELECT cast(code AS INT) FROM sensors" \
  cs_byte_int "SELECT cast(b AS INT) FROM sensors" \
  cs_ok_int "SELECT cast(ok AS INT) FROM sensors" \
  cs_ok_string "SELECT cast(ok AS STRING) FROM sensors" \
  cs_char_string "SELECT cast(ch AS STRING) FROM sensors" \
  cs_note_varchar "SELECT cast(note AS VARCHAR) FROM sensors" \
  cs_note_symbol "SELECT cast(note AS SYMBOL) FROM sensors" \
  cs_note_long "SELECT cast(note AS LONG) FROM sensors" \
  cs_location_string "SELECT cast(location AS STRING) FROM sensors" \
  cs_ts_string "SELECT cast(ts AS STRING) FROM sensors" \
  cs_ts_long "SELECT cast(ts AS LONG) FROM sensors" \
  cs_ts_date "SELECT cast(ts AS DATE) FROM sensors" \
  cs_case "SELECT CAST(ID AS INT) FROM sensors" \
  cs_lower "SELECT cast(id as int) FROM sensors" \
  cs_order "SELECT cast(id AS INT) FROM sensors ORDER BY cast(id AS INT)" \
  cs_where "SELECT cast(id AS INT) FROM sensors WHERE id = 1" \
  cs_limit_zero "SELECT cast(id AS INT) FROM sensors LIMIT 0" \
  da_qualified_ts "SELECT dateadd('d', 1, s.ts) FROM sensors AS s" \
  da_day "SELECT dateadd('d', 1, ts) FROM sensors" \
  da_hour "SELECT dateadd('h', -1, ts) FROM sensors" \
  da_month "SELECT dateadd('M', 1, ts) FROM sensors" \
  da_month_back "SELECT dateadd('M', -1, ts) FROM sensors" \
  da_year "SELECT dateadd('y', 1, ts) FROM sensors" \
  da_minute "SELECT dateadd('m', 1, ts) FROM sensors" \
  da_week "SELECT dateadd('w', 1, ts) FROM sensors" \
  da_second "SELECT dateadd('s', 1, ts) FROM sensors" \
  da_nano "SELECT dateadd('n', 1500, ts) FROM sensors" \
  da_hour_upper "SELECT dateadd('H', 1, ts) FROM sensors" \
  da_milli "SELECT dateadd('T', 1, ts) FROM sensors" \
  da_micro "SELECT dateadd('u', 1, ts) FROM sensors" \
  da_flags "SELECT dateadd('d', flags, ts) FROM sensors" \
  da_case "SELECT DATEADD('d', 1, ts) FROM sensors" \
  da_order "SELECT dateadd('d', 1, ts) FROM sensors ORDER BY dateadd('d', 1, ts)" \
  da_flags_order "SELECT dateadd('d', flags, ts) FROM sensors ORDER BY dateadd('d', flags, ts)" \
  da_where "SELECT dateadd('d', 1, ts) FROM sensors WHERE id = 1" \
  da_limit_zero "SELECT dateadd('d', 1, ts) FROM sensors LIMIT 0" \
  df_qualified_ts "SELECT datediff('d', s.ts, s.ts) FROM sensors AS s" \
  df_day "SELECT datediff('d', ts, ts) FROM sensors" \
  df_second "SELECT datediff('s', ts, '2020-01-02T03:04:06.000000Z') FROM sensors" \
  df_hour "SELECT datediff('h', ts, '2020-01-02T06:04:05.000000Z') FROM sensors" \
  df_month_short "SELECT datediff('M', ts, '2020-02-02T03:04:04.000000Z') FROM sensors" \
  df_month "SELECT datediff('M', ts, '2020-02-02T03:04:05.000000Z') FROM sensors" \
  df_micro "SELECT datediff('u', ts, ts) FROM sensors" \
  df_id "SELECT datediff('d', ts, id) FROM sensors" \
  df_bad "SELECT datediff('x', ts, ts) FROM sensors" \
  df_case "SELECT DATEDIFF('s', ts, ts) FROM sensors" \
  df_order "SELECT datediff('s', ts, '2020-01-02T03:04:06.000000Z') FROM sensors ORDER BY datediff('s', ts, '2020-01-02T03:04:06.000000Z')" \
  df_where "SELECT datediff('s', ts, '2020-01-02T03:04:06.000000Z') FROM sensors WHERE id = 1" \
  df_limit_zero "SELECT datediff('d', ts, ts) FROM sensors LIMIT 0" \
  yr_qualified_ts "SELECT year(s.ts) FROM sensors AS s" \
  yr_ts "SELECT year(ts) FROM sensors" \
  yr_id "SELECT year(id) FROM sensors" \
  yr_lit "SELECT year('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1" \
  yr_prev "SELECT year('2019-12-31T23:00:00.000000Z') FROM sensors LIMIT 1" \
  yr_case "SELECT YEAR(TS) FROM sensors" \
  yr_order "SELECT year(id) FROM sensors ORDER BY year(id)" \
  yr_where "SELECT year(ts) FROM sensors WHERE id = 1" \
  yr_limit_zero "SELECT year(ts) FROM sensors LIMIT 0" \
  mo_qualified_ts "SELECT month(s.ts) FROM sensors AS s" \
  mo_ts "SELECT month(ts) FROM sensors" \
  mo_id "SELECT month(id) FROM sensors" \
  mo_lit "SELECT month('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1" \
  mo_prev "SELECT month('2019-12-31T23:00:00.000000Z') FROM sensors LIMIT 1" \
  mo_case "SELECT MONTH(TS) FROM sensors" \
  mo_order "SELECT month(id) FROM sensors ORDER BY month(id)" \
  mo_where "SELECT month(ts) FROM sensors WHERE id = 1" \
  mo_limit_zero "SELECT month(ts) FROM sensors LIMIT 0" \
  dy_qualified_ts "SELECT day(s.ts) FROM sensors AS s" \
  dy_ts "SELECT day(ts) FROM sensors" \
  dy_id "SELECT day(id) FROM sensors" \
  dy_lit "SELECT day('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1" \
  dy_prev "SELECT day('2019-12-31T23:00:00.000000Z') FROM sensors LIMIT 1" \
  dy_case "SELECT DAY(TS) FROM sensors" \
  dy_order "SELECT day(id) FROM sensors ORDER BY day(id)" \
  dy_where "SELECT day(ts) FROM sensors WHERE id = 1" \
  dy_limit_zero "SELECT day(ts) FROM sensors LIMIT 0" \
  hr_qualified_ts "SELECT hour(s.ts) FROM sensors AS s" \
  hr_ts "SELECT hour(ts) FROM sensors" \
  hr_id "SELECT hour(id) FROM sensors" \
  hr_lit "SELECT hour('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1" \
  hr_prev "SELECT hour('2019-12-31T23:00:00.000000Z') FROM sensors LIMIT 1" \
  hr_case "SELECT HOUR(TS) FROM sensors" \
  hr_order "SELECT hour(id) FROM sensors ORDER BY hour(id)" \
  hr_where "SELECT hour(ts) FROM sensors WHERE id = 1" \
  hr_limit_zero "SELECT hour(ts) FROM sensors LIMIT 0" \
  mi_qualified_ts "SELECT minute(s.ts) FROM sensors AS s" \
  mi_ts "SELECT minute(ts) FROM sensors" \
  mi_id "SELECT minute(id) FROM sensors" \
  mi_lit "SELECT minute('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1" \
  mi_prev "SELECT minute('2019-12-31T23:59:00.000000Z') FROM sensors LIMIT 1" \
  mi_case "SELECT MINUTE(TS) FROM sensors" \
  mi_order "SELECT minute(id) FROM sensors ORDER BY minute(id)" \
  mi_where "SELECT minute(ts) FROM sensors WHERE id = 1" \
  mi_limit_zero "SELECT minute(ts) FROM sensors LIMIT 0" \
  se_qualified_ts "SELECT second(s.ts) FROM sensors AS s" \
  se_ts "SELECT second(ts) FROM sensors" \
  se_id "SELECT second(id) FROM sensors" \
  se_lit "SELECT second('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1" \
  se_prev "SELECT second('2019-12-31T23:59:59.000000Z') FROM sensors LIMIT 1" \
  se_case "SELECT SECOND(TS) FROM sensors" \
  se_order "SELECT second(id) FROM sensors ORDER BY second(id)" \
  se_where "SELECT second(ts) FROM sensors WHERE id = 1" \
  se_limit_zero "SELECT second(ts) FROM sensors LIMIT 0" \
  ms_qualified_ts "SELECT millis(s.ts) FROM sensors AS s" \
  ms_ts "SELECT millis(ts) FROM sensors" \
  ms_id "SELECT millis(id) FROM sensors" \
  ms_lit "SELECT millis('2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1" \
  ms_trunc "SELECT millis('2020-01-02T03:04:05.123999Z') FROM sensors LIMIT 1" \
  ms_case "SELECT MILLIS(TS) FROM sensors" \
  ms_order "SELECT millis(id) FROM sensors ORDER BY millis(id)" \
  ms_where "SELECT millis(ts) FROM sensors WHERE id = 1" \
  ms_limit_zero "SELECT millis(ts) FROM sensors LIMIT 0" \
  mc_qualified_ts "SELECT micros(s.ts) FROM sensors AS s" \
  mc_ts "SELECT micros(ts) FROM sensors" \
  mc_id "SELECT micros(id) FROM sensors" \
  mc_lit "SELECT micros('2020-01-02T03:04:05.000123Z') FROM sensors LIMIT 1" \
  mc_within "SELECT micros('2020-01-02T03:04:05.001123Z') FROM sensors LIMIT 1" \
  mc_case "SELECT MICROS(TS) FROM sensors" \
  mc_order "SELECT micros(id) FROM sensors ORDER BY micros(id)" \
  mc_where "SELECT micros(ts) FROM sensors WHERE id = 1" \
  mc_limit_zero "SELECT micros(ts) FROM sensors LIMIT 0" \
  dw_qualified_ts "SELECT day_of_week(s.ts) FROM sensors AS s" \
  dw_ts "SELECT day_of_week(ts) FROM sensors" \
  dw_id "SELECT day_of_week(id) FROM sensors" \
  dw_lit "SELECT day_of_week('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1" \
  dw_sun "SELECT day_of_week('2020-01-05T00:00:00.000000Z') FROM sensors LIMIT 1" \
  dw_mon "SELECT day_of_week('2020-01-06T00:00:00.000000Z') FROM sensors LIMIT 1" \
  dw_case "SELECT DAY_OF_WEEK(TS) FROM sensors" \
  dw_order "SELECT day_of_week(id) FROM sensors ORDER BY day_of_week(id)" \
  dw_where "SELECT day_of_week(ts) FROM sensors WHERE id = 1" \
  dw_limit_zero "SELECT day_of_week(ts) FROM sensors LIMIT 0" \
  wy_qualified_ts "SELECT week_of_year(s.ts) FROM sensors AS s" \
  wy_ts "SELECT week_of_year(ts) FROM sensors" \
  wy_id "SELECT week_of_year(id) FROM sensors" \
  wy_lit "SELECT week_of_year('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1" \
  wy_prev "SELECT week_of_year('2019-12-29T00:00:00.000000Z') FROM sensors LIMIT 1" \
  wy_w53 "SELECT week_of_year('2020-12-31T00:00:00.000000Z') FROM sensors LIMIT 1" \
  wy_ny "SELECT week_of_year('2021-01-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  wy_case "SELECT WEEK_OF_YEAR(TS) FROM sensors" \
  wy_order "SELECT week_of_year(id) FROM sensors ORDER BY week_of_year(id)" \
  wy_where "SELECT week_of_year(ts) FROM sensors WHERE id = 1" \
  wy_limit_zero "SELECT week_of_year(ts) FROM sensors LIMIT 0" \
  dt_qualified_ts "SELECT date_trunc('day', s.ts) FROM sensors AS s" \
  dt_day "SELECT date_trunc('day', ts) FROM sensors" \
  dt_year "SELECT date_trunc('year', id) FROM sensors" \
  dt_minute "SELECT date_trunc('minute', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1" \
  dt_week "SELECT date_trunc('week', id) FROM sensors" \
  dt_mill "SELECT date_trunc('millennium', ts) FROM sensors LIMIT 1" \
  dt_cent "SELECT date_trunc('century', '2008-01-01T04:15:11.123000Z') FROM sensors LIMIT 1" \
  dt_dec "SELECT date_trunc('decade', '2008-01-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  dt_q "SELECT date_trunc('quarter', '2020-05-15T12:30:00.000000Z') FROM sensors LIMIT 1" \
  dt_ms "SELECT date_trunc('millisecond', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1" \
  dt_case "SELECT DATE_TRUNC('day', TS) FROM sensors LIMIT 1" \
  dt_order "SELECT date_trunc('hour', id) FROM sensors ORDER BY date_trunc('hour', id)" \
  dt_where "SELECT date_trunc('day', ts) FROM sensors WHERE id = 1" \
  dt_zero "SELECT date_trunc('day', ts) FROM sensors LIMIT 0" \
  tf_qualified_ts "SELECT timestamp_floor('d', s.ts) FROM sensors AS s" \
  tf_day "SELECT timestamp_floor('d', ts) FROM sensors" \
  tf_year "SELECT timestamp_floor('y', id) FROM sensors" \
  tf_2h "SELECT timestamp_floor('2h', id) FROM sensors" \
  tf_3d "SELECT timestamp_floor('3d', '2020-01-05T12:00:00.000000Z') FROM sensors LIMIT 1" \
  tf_3days "SELECT timestamp_floor('3d', id) FROM sensors" \
  tf_2m "SELECT timestamp_floor('2M', '2020-05-15T12:30:00.000000Z') FROM sensors LIMIT 1" \
  tf_2y "SELECT timestamp_floor('2y', '2021-06-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  tf_2w "SELECT timestamp_floor('2w', ts) FROM sensors LIMIT 1" \
  tf_ms "SELECT timestamp_floor('5T', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1" \
  tf_us "SELECT timestamp_floor('10U', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1" \
  tf_case "SELECT TIMESTAMP_FLOOR('d', TS) FROM sensors LIMIT 1" \
  tf_order "SELECT timestamp_floor('h', id) FROM sensors ORDER BY timestamp_floor('h', id)" \
  tf_where "SELECT timestamp_floor('d', ts) FROM sensors WHERE id = 1" \
  tf_zero "SELECT timestamp_floor('d', ts) FROM sensors LIMIT 0" \
  tc_qualified_ts "SELECT timestamp_ceil('d', s.ts) FROM sensors AS s" \
  tc_day "SELECT timestamp_ceil('d', ts) FROM sensors" \
  tc_year "SELECT timestamp_ceil('y', id) FROM sensors" \
  tc_hour_id "SELECT timestamp_ceil('h', id) FROM sensors" \
  tc_week "SELECT timestamp_ceil('w', '2020-01-06T00:00:00.000000Z') FROM sensors LIMIT 1" \
  tc_month "SELECT timestamp_ceil('M', '2020-05-15T12:30:00.000000Z') FROM sensors LIMIT 1" \
  tc_ms "SELECT timestamp_ceil('T', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1" \
  tc_us "SELECT timestamp_ceil('U', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1" \
  tc_case "SELECT TIMESTAMP_CEIL('d', TS) FROM sensors LIMIT 1" \
  tc_order "SELECT timestamp_ceil('h', id) FROM sensors ORDER BY timestamp_ceil('h', id)" \
  tc_where "SELECT timestamp_ceil('d', ts) FROM sensors WHERE id = 1" \
  tc_zero "SELECT timestamp_ceil('d', ts) FROM sensors LIMIT 0" \
  ly_qualified_ts "SELECT is_leap_year(s.ts) FROM sensors AS s" \
  ly_ts "SELECT is_leap_year(ts) FROM sensors" \
  ly_id "SELECT is_leap_year(id) FROM sensors" \
  ly_2020 "SELECT is_leap_year('2020-01-02T00:00:00.000000Z') FROM sensors LIMIT 1" \
  ly_2019 "SELECT is_leap_year('2019-12-31T00:00:00.000000Z') FROM sensors LIMIT 1" \
  ly_1900 "SELECT is_leap_year('1900-01-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  ly_2000 "SELECT is_leap_year('2000-01-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  ly_null "SELECT is_leap_year(null) FROM sensors LIMIT 1" \
  ly_case "SELECT IS_LEAP_YEAR(TS) FROM sensors LIMIT 1" \
  ly_where "SELECT is_leap_year(ts) FROM sensors WHERE id = 1" \
  ly_zero "SELECT is_leap_year(ts) FROM sensors LIMIT 0" \
  dm_qualified_ts "SELECT days_in_month(s.ts) FROM sensors AS s" \
  dm_ts "SELECT days_in_month(ts) FROM sensors" \
  dm_id "SELECT days_in_month(id) FROM sensors" \
  dm_feb "SELECT days_in_month('2020-02-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  dm_feb19 "SELECT days_in_month('2019-02-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  dm_1900 "SELECT days_in_month('1900-02-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  dm_2000 "SELECT days_in_month('2000-02-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  dm_apr "SELECT days_in_month('2020-04-15T00:00:00.000000Z') FROM sensors LIMIT 1" \
  dm_null "SELECT days_in_month(null) FROM sensors LIMIT 1" \
  dm_case "SELECT DAYS_IN_MONTH(TS) FROM sensors LIMIT 1" \
  dm_order "SELECT days_in_month(id) FROM sensors ORDER BY days_in_month(id)" \
  dm_where "SELECT days_in_month(ts) FROM sensors WHERE id = 1" \
  dm_zero "SELECT days_in_month(ts) FROM sensors LIMIT 0" \
  ts_day "SELECT to_str(ts, 'yyyy-MM-dd') FROM sensors" \
  tostr_qualified_ts "SELECT to_str(s.ts, 'yyyy-MM-dd HH:mm:ss.SSSUUU') FROM sensors AS s ORDER BY s.ts" \
  ts_id "SELECT to_str(id, 'yyyy-MM-dd') FROM sensors" \
  ts_frac "SELECT to_str('2020-01-02T03:04:05.123456Z', 'SSS UUU') FROM sensors LIMIT 1" \
  ts_ampm "SELECT to_str('2020-01-02T15:07:09.000000Z', 'h:mm a') FROM sensors LIMIT 1" \
  ts_k "SELECT to_str('2020-01-02T00:00:00.000000Z', 'k') FROM sensors LIMIT 1" \
  ts_names "SELECT to_str(ts, 'EEE MMM') FROM sensors LIMIT 1" \
  ts_week "SELECT to_str('2019-12-31T00:00:00.000000Z', 'w ww YYYY') FROM sensors LIMIT 1" \
  ts_quote "SELECT to_str(ts, 'yyyy''Q''MM') FROM sensors LIMIT 1" \
  ts_doy "SELECT to_str('2020-03-01T00:00:00.000000Z', 'D') FROM sensors LIMIT 1" \
  ts_dow "SELECT to_str('2020-01-05T00:00:00.000000Z', 'u') FROM sensors LIMIT 1" \
  ts_era "SELECT to_str('0001-01-01T00:00:00.000000Z', 'G yyyy') FROM sensors LIMIT 1" \
  ts_null "SELECT to_str(null, 'yyyy') FROM sensors LIMIT 1" \
  ts_case "SELECT TO_STR(TS, 'yyyy') FROM sensors LIMIT 1" \
  ts_order "SELECT to_str(id, 'yyyy-MM-dd') FROM sensors ORDER BY to_str(id, 'yyyy-MM-dd')" \
  ts_where "SELECT to_str(ts, 'yyyy-MM-dd') FROM sensors WHERE id = 1" \
  ts_zero "SELECT to_str(ts, 'yyyy-MM-dd') FROM sensors LIMIT 0" \
  em_qualified_ts "SELECT is_end_of_month(s.ts) FROM sensors AS s" \
  em_ts "SELECT is_end_of_month(ts) FROM sensors" \
  em_id "SELECT is_end_of_month(id) FROM sensors" \
  em_jan "SELECT is_end_of_month('2020-01-31T00:00:00.000000Z') FROM sensors LIMIT 1" \
  em_leap "SELECT is_end_of_month('2020-02-29T12:00:00.000000Z') FROM sensors LIMIT 1" \
  em_feb28 "SELECT is_end_of_month('2020-02-28T00:00:00.000000Z') FROM sensors LIMIT 1" \
  em_feb19 "SELECT is_end_of_month('2019-02-28T00:00:00.000000Z') FROM sensors LIMIT 1" \
  em_apr "SELECT is_end_of_month('2020-04-30T00:00:00.000000Z') FROM sensors LIMIT 1" \
  em_mid "SELECT is_end_of_month('2020-04-15T00:00:00.000000Z') FROM sensors LIMIT 1" \
  em_null "SELECT is_end_of_month(null) FROM sensors LIMIT 1" \
  em_case "SELECT IS_END_OF_MONTH(TS) FROM sensors LIMIT 1" \
  em_order "SELECT is_end_of_month(id) FROM sensors ORDER BY is_end_of_month(id)" \
  em_where "SELECT is_end_of_month(ts) FROM sensors WHERE id = 1" \
  em_zero "SELECT is_end_of_month(ts) FROM sensors LIMIT 0" \
  ds_qualified_ts "SELECT day_of_week_sunday_first(s.ts) FROM sensors AS s" \
  ds_ts "SELECT day_of_week_sunday_first(ts) FROM sensors" \
  ds_id "SELECT day_of_week_sunday_first(id) FROM sensors" \
  ds_sun "SELECT day_of_week_sunday_first('2020-01-05T00:00:00.000000Z') FROM sensors LIMIT 1" \
  ds_mon "SELECT day_of_week_sunday_first('2020-01-06T00:00:00.000000Z') FROM sensors LIMIT 1" \
  ds_sat "SELECT day_of_week_sunday_first('2020-01-04T00:00:00.000000Z') FROM sensors LIMIT 1" \
  ds_null "SELECT day_of_week_sunday_first(null) FROM sensors LIMIT 1" \
  ds_case "SELECT DAY_OF_WEEK_SUNDAY_FIRST(TS) FROM sensors LIMIT 1" \
  ds_order "SELECT day_of_week_sunday_first(id) FROM sensors ORDER BY day_of_week_sunday_first(id)" \
  ds_where "SELECT day_of_week_sunday_first(ts) FROM sensors WHERE id = 1" \
  ds_zero "SELECT day_of_week_sunday_first(ts) FROM sensors LIMIT 0" \
  tt_one "SELECT to_timestamp('1') FROM sensors LIMIT 1" \
  tt_neg "SELECT to_timestamp('-1') FROM sensors LIMIT 1" \
  tt_zero_us "SELECT to_timestamp('0') FROM sensors LIMIT 1" \
  tt_sep "SELECT to_timestamp('1_000') FROM sensors LIMIT 1" \
  tt_suffix "SELECT to_timestamp('1L') FROM sensors LIMIT 1" \
  tt_empty "SELECT to_timestamp('') FROM sensors LIMIT 1" \
  tt_max "SELECT to_timestamp('9223372036854775807') FROM sensors LIMIT 1" \
  tt_min "SELECT to_timestamp('-9223372036854775808') FROM sensors LIMIT 1" \
  tt_note "SELECT to_timestamp(note) FROM sensors" \
  tt_ch "SELECT to_timestamp(ch) FROM sensors" \
  tt_loc "SELECT to_timestamp(location) FROM sensors" \
  tt_null "SELECT to_timestamp(null) FROM sensors LIMIT 1" \
  tt_case "SELECT TO_TIMESTAMP('1') FROM sensors LIMIT 1" \
  tt_order "SELECT to_timestamp(note) FROM sensors ORDER BY to_timestamp(note)" \
  tt_where "SELECT to_timestamp('1') FROM sensors WHERE id = 1" \
  tt_limit "SELECT to_timestamp('1') FROM sensors LIMIT 0" \
  tp_date "SELECT to_timestamp('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 1" \
  tp_qualified_note "SELECT to_timestamp(s.note, 'yyyy-MM-dd') FROM sensors AS s ORDER BY s.id" \
  tp_loose "SELECT to_timestamp('2020-1-2', 'yyyy-M-d') FROM sensors LIMIT 1" \
  tp_yy "SELECT to_timestamp('20', 'yy') FROM sensors LIMIT 1" \
  tp_yy69 "SELECT to_timestamp('69', 'yy') FROM sensors LIMIT 1" \
  tp_time "SELECT to_timestamp('2020-01-02 15:07:09', 'yyyy-MM-dd HH:mm:ss') FROM sensors LIMIT 1" \
  tp_frac "SELECT to_timestamp('03:04:05.123456', 'HH:mm:ss.SSSUUU') FROM sensors LIMIT 1" \
  tp_mon "SELECT to_timestamp('Jan 2, 2020', 'MMM d, yyyy') FROM sensors LIMIT 1" \
  tp_long "SELECT to_timestamp('January 2, 2020', 'MMMM d, yyyy') FROM sensors LIMIT 1" \
  tp_pm "SELECT to_timestamp('3 PM', 'h a') FROM sensors LIMIT 1" \
  tp_noon "SELECT to_timestamp('12 PM', 'h a') FROM sensors LIMIT 1" \
  tp_mid "SELECT to_timestamp('12 AM', 'h a') FROM sensors LIMIT 1" \
  tp_note "SELECT to_timestamp(note, 'yyyy-MM-dd') FROM sensors" \
  tp_null "SELECT to_timestamp(null, 'yyyy-MM-dd') FROM sensors LIMIT 1" \
  tp_bad "SELECT to_timestamp('nope', 'yyyy-MM-dd') FROM sensors LIMIT 1" \
  tp_case "SELECT TO_TIMESTAMP('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 1" \
  tp_order "SELECT to_timestamp(note, 'yyyy-MM-dd') FROM sensors ORDER BY to_timestamp(note, 'yyyy-MM-dd')" \
  tp_where "SELECT to_timestamp('2020-01-02', 'yyyy-MM-dd') FROM sensors WHERE id = 1" \
  tp_zero "SELECT to_timestamp('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 0" \
  xt_year "SELECT extract(year FROM ts) FROM sensors" \
  xt_qualified_ts "SELECT extract(year FROM s.ts) FROM sensors AS s ORDER BY s.ts" \
  xt_id "SELECT extract(year FROM id) FROM sensors" \
  xt_hour "SELECT extract(hour FROM ts) FROM sensors" \
  xt_dow "SELECT extract(dow FROM ts) FROM sensors" \
  xt_sun "SELECT extract(dow FROM '2020-01-05T00:00:00.000000Z') FROM sensors LIMIT 1" \
  xt_iso "SELECT extract(isodow FROM '2020-01-05T00:00:00.000000Z') FROM sensors LIMIT 1" \
  xt_doy "SELECT extract(doy FROM '2020-03-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  xt_week "SELECT extract(week FROM '2019-12-31T00:00:00.000000Z') FROM sensors LIMIT 1" \
  xt_iy "SELECT extract(isoyear FROM '2019-12-31T00:00:00.000000Z') FROM sensors LIMIT 1" \
  xt_cen "SELECT extract(century FROM '2000-01-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  xt_dec "SELECT extract(decade FROM '2008-06-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  xt_mil "SELECT extract(millennium FROM '2000-01-01T00:00:00.000000Z') FROM sensors LIMIT 1" \
  xt_q "SELECT extract(quarter FROM '2020-05-15T00:00:00.000000Z') FROM sensors LIMIT 1" \
  xt_ep "SELECT extract(epoch FROM id) FROM sensors" \
  xt_us "SELECT extract(microseconds FROM '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1" \
  xt_ms "SELECT extract(milliseconds FROM '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1" \
  xt_ns "SELECT extract(nanoseconds FROM '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1" \
  xt_null "SELECT extract(year FROM null) FROM sensors LIMIT 1" \
  xt_str "SELECT extract('YEAR' FROM ts) FROM sensors LIMIT 1" \
  xt_case "SELECT EXTRACT(YEAR FROM TS) FROM sensors LIMIT 1" \
  xt_order "SELECT extract(year FROM id) FROM sensors ORDER BY extract(year FROM id)" \
  xt_where "SELECT extract(year FROM ts) FROM sensors WHERE id = 1" \
  xt_zero "SELECT extract(year FROM ts) FROM sensors LIMIT 0" \
  td_date "SELECT to_date('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 1" \
  td_loose "SELECT to_date('2020-1-2', 'yyyy-M-d') FROM sensors LIMIT 1" \
  td_yy "SELECT to_date('20', 'yy') FROM sensors LIMIT 1" \
  td_yy69 "SELECT to_date('69', 'yy') FROM sensors LIMIT 1" \
  td_time "SELECT to_date('2020-01-02 15:07:09', 'yyyy-MM-dd HH:mm:ss') FROM sensors LIMIT 1" \
  td_frac "SELECT to_date('03:04:05.123', 'HH:mm:ss.SSS') FROM sensors LIMIT 1" \
  td_badu "SELECT to_date('03:04:05.123456', 'HH:mm:ss.SSSUUU') FROM sensors LIMIT 1" \
  td_mon "SELECT to_date('Jan 2, 2020', 'MMM d, yyyy') FROM sensors LIMIT 1" \
  td_pm "SELECT to_date('3 PM', 'h a') FROM sensors LIMIT 1" \
  td_mid "SELECT to_date('12 AM', 'h a') FROM sensors LIMIT 1" \
  td_lit "SELECT to_date('U', 'U') FROM sensors LIMIT 1" \
  td_leap "SELECT to_date('2020-02-29', 'yyyy-MM-dd') FROM sensors LIMIT 1" \
  td_nleap "SELECT to_date('2019-02-29', 'yyyy-MM-dd') FROM sensors LIMIT 1" \
  td_note "SELECT to_date(note, 'yyyy-MM-dd') FROM sensors" \
  td_qualified_note "SELECT to_date(s.note, 'yyyy-MM-dd') FROM sensors AS s ORDER BY s.id" \
  td_sym "SELECT to_date(location, 'yyyy-MM-dd') FROM sensors LIMIT 1" \
  td_null "SELECT to_date(null, 'yyyy-MM-dd') FROM sensors LIMIT 1" \
  td_bad "SELECT to_date('nope', 'yyyy-MM-dd') FROM sensors LIMIT 1" \
  td_case "SELECT TO_DATE('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 1" \
  td_order "SELECT to_date(note, 'yyyy-MM-dd') FROM sensors ORDER BY to_date(note, 'yyyy-MM-dd')" \
  td_where "SELECT to_date('2020-01-02', 'yyyy-MM-dd') FROM sensors WHERE id = 1" \
  td_zero "SELECT to_date('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 0" \
  m5_abc "SELECT md5('abc') FROM sensors LIMIT 1" \
  m5_qualified_tag "SELECT md5(s.tag) FROM sensors AS s ORDER BY s.ts" \
  m5_empty "SELECT md5('') FROM sensors LIMIT 1" \
  m5_null "SELECT md5(null) FROM sensors LIMIT 1" \
  m5_note "SELECT md5(note) FROM sensors" \
  m5_sym "SELECT md5(location) FROM sensors LIMIT 1" \
  m5_beta "SELECT md5('β') FROM sensors LIMIT 1" \
  m5_tokyo "SELECT md5('東京') FROM sensors LIMIT 1" \
  m5_case "SELECT MD5('abc') FROM sensors LIMIT 1" \
  m5_order "SELECT md5(note) FROM sensors ORDER BY md5(note)" \
  m5_where "SELECT md5(note) FROM sensors WHERE id = 1" \
  m5_zero "SELECT md5(note) FROM sensors LIMIT 0" \
  s1_abc "SELECT sha1('abc') FROM sensors LIMIT 1" \
  s1_qualified_tag "SELECT sha1(s.tag) FROM sensors AS s ORDER BY s.ts" \
  s1_empty "SELECT sha1('') FROM sensors LIMIT 1" \
  s1_null "SELECT sha1(null) FROM sensors LIMIT 1" \
  s1_note "SELECT sha1(note) FROM sensors" \
  s1_sym "SELECT sha1(location) FROM sensors LIMIT 1" \
  s1_beta "SELECT sha1('β') FROM sensors LIMIT 1" \
  s1_tokyo "SELECT sha1('東京') FROM sensors LIMIT 1" \
  s1_case "SELECT SHA1('abc') FROM sensors LIMIT 1" \
  s1_order "SELECT sha1(note) FROM sensors ORDER BY sha1(note)" \
  s1_where "SELECT sha1(note) FROM sensors WHERE id = 1" \
  s1_zero "SELECT sha1(note) FROM sensors LIMIT 0" \
  s2_abc "SELECT sha256('abc') FROM sensors LIMIT 1" \
  s2_qualified_tag "SELECT sha256(s.tag) FROM sensors AS s ORDER BY s.ts" \
  s2_empty "SELECT sha256('') FROM sensors LIMIT 1" \
  s2_null "SELECT sha256(null) FROM sensors LIMIT 1" \
  s2_note "SELECT sha256(note) FROM sensors" \
  s2_sym "SELECT sha256(location) FROM sensors LIMIT 1" \
  s2_beta "SELECT sha256('β') FROM sensors LIMIT 1" \
  s2_tokyo "SELECT sha256('東京') FROM sensors LIMIT 1" \
  s2_case "SELECT SHA256('abc') FROM sensors LIMIT 1" \
  s2_order "SELECT sha256(note) FROM sensors ORDER BY sha256(note)" \
  s2_where "SELECT sha256(note) FROM sensors WHERE id = 1" \
  s2_zero "SELECT sha256(note) FROM sensors LIMIT 0" \
  sn_zero_lit "SELECT sin(0) FROM sensors LIMIT 1" \
  sn_one "SELECT sin(1) FROM sensors LIMIT 1" \
  sn_neg "SELECT sin(-1) FROM sensors LIMIT 1" \
  sn_neg0 "SELECT sin(-0.0) FROM sensors LIMIT 1" \
  sn_null "SELECT sin(null) FROM sensors LIMIT 1" \
  sn_id "SELECT sin(id) FROM sensors" \
  sn_read "SELECT sin(reading) FROM sensors" \
  sn_qualified_reading "SELECT sin(s.reading) FROM sensors AS s ORDER BY s.ts" \
  sn_score "SELECT sin(score) FROM sensors LIMIT 1" \
  sn_flags "SELECT sin(flags) FROM sensors LIMIT 1" \
  sn_byte "SELECT sin(b) FROM sensors LIMIT 1" \
  sn_short "SELECT sin(code) FROM sensors LIMIT 1" \
  sn_ts "SELECT sin(ts) FROM sensors LIMIT 1" \
  sn_day "SELECT sin(day) FROM sensors LIMIT 1" \
  sn_text "SELECT sin('1.5') FROM sensors LIMIT 1" \
  sn_ws "SELECT sin(' 1') FROM sensors LIMIT 1" \
  sn_suffix "SELECT sin('1.5d') FROM sensors LIMIT 1" \
  sn_nan "SELECT sin('NaN') FROM sensors LIMIT 1" \
  sn_case "SELECT SIN(0) FROM sensors LIMIT 1" \
  sn_note "SELECT sin(note) FROM sensors WHERE id = 2" \
  sn_where "SELECT sin(id) FROM sensors WHERE id = 1" \
  sn_order "SELECT sin(id) FROM sensors ORDER BY sin(id)" \
  sn_zero "SELECT sin(id) FROM sensors LIMIT 0" \
  sn_ch0 "SELECT sin(ch) FROM sensors LIMIT 0" \
  co_zero_lit "SELECT cos(0) FROM sensors LIMIT 1" \
  co_one "SELECT cos(1) FROM sensors LIMIT 1" \
  co_neg "SELECT cos(-1) FROM sensors LIMIT 1" \
  co_neg0 "SELECT cos(-0.0) FROM sensors LIMIT 1" \
  co_null "SELECT cos(null) FROM sensors LIMIT 1" \
  co_id "SELECT cos(id) FROM sensors" \
  co_read "SELECT cos(reading) FROM sensors" \
  co_qualified_reading "SELECT cos(s.reading) FROM sensors AS s ORDER BY s.ts" \
  tn_qualified_reading "SELECT tan(s.reading) FROM sensors AS s ORDER BY s.ts" \
  an_qualified_reading "SELECT asin(s.reading) FROM sensors AS s ORDER BY s.ts" \
  ac_qualified_reading "SELECT acos(s.reading) FROM sensors AS s ORDER BY s.ts" \
  at_qualified_reading "SELECT atan(s.reading) FROM sensors AS s ORDER BY s.ts" \
  a2_qualified_reading "SELECT atan2(s.reading, s.reading) FROM sensors AS s ORDER BY s.ts" \
  dg_qualified_reading "SELECT degrees(s.reading) FROM sensors AS s ORDER BY s.ts" \
  ra_qualified_reading "SELECT radians(s.reading) FROM sensors AS s ORDER BY s.ts" \
  ct_qualified_reading "SELECT cot(s.reading) FROM sensors AS s ORDER BY s.ts" \
  co_score "SELECT cos(score) FROM sensors LIMIT 1" \
  co_flags "SELECT cos(flags) FROM sensors LIMIT 1" \
  co_byte "SELECT cos(b) FROM sensors LIMIT 1" \
  co_short "SELECT cos(code) FROM sensors LIMIT 1" \
  co_ts "SELECT cos(ts) FROM sensors LIMIT 1" \
  co_day "SELECT cos(day) FROM sensors LIMIT 1" \
  co_text "SELECT cos('1.5') FROM sensors LIMIT 1" \
  co_ws "SELECT cos(' 1') FROM sensors LIMIT 1" \
  co_suffix "SELECT cos('1.5d') FROM sensors LIMIT 1" \
  co_nan "SELECT cos('NaN') FROM sensors LIMIT 1" \
  co_case "SELECT COS(0) FROM sensors LIMIT 1" \
  co_note "SELECT cos(note) FROM sensors WHERE id = 2" \
  co_where "SELECT cos(id) FROM sensors WHERE id = 1" \
  co_order "SELECT cos(id) FROM sensors ORDER BY cos(id)" \
  co_zero "SELECT cos(id) FROM sensors LIMIT 0" \
  co_ch0 "SELECT cos(ch) FROM sensors LIMIT 0" \
  tn_zero_lit "SELECT tan(0) FROM sensors LIMIT 1" \
  tn_one "SELECT tan(1) FROM sensors LIMIT 1" \
  tn_neg "SELECT tan(-1) FROM sensors LIMIT 1" \
  tn_neg0 "SELECT tan(-0.0) FROM sensors LIMIT 1" \
  tn_null "SELECT tan(null) FROM sensors LIMIT 1" \
  tn_id "SELECT tan(id) FROM sensors" \
  tn_read "SELECT tan(reading) FROM sensors" \
  tn_score "SELECT tan(score) FROM sensors LIMIT 1" \
  tn_flags "SELECT tan(flags) FROM sensors LIMIT 1" \
  tn_byte "SELECT tan(b) FROM sensors LIMIT 1" \
  tn_ts "SELECT tan(ts) FROM sensors LIMIT 1" \
  tn_day "SELECT tan(day) FROM sensors LIMIT 1" \
  tn_text "SELECT tan('1.5') FROM sensors LIMIT 1" \
  tn_ws "SELECT tan(' 1') FROM sensors LIMIT 1" \
  tn_suffix "SELECT tan('1.5d') FROM sensors LIMIT 1" \
  tn_nan "SELECT tan('NaN') FROM sensors LIMIT 1" \
  tn_case "SELECT TAN(0) FROM sensors LIMIT 1" \
  tn_note "SELECT tan(note) FROM sensors WHERE id = 2" \
  tn_where "SELECT tan(id) FROM sensors WHERE id = 1" \
  tn_order "SELECT tan(id) FROM sensors ORDER BY tan(id)" \
  tn_zero "SELECT tan(id) FROM sensors LIMIT 0" \
  tn_ch0 "SELECT tan(ch) FROM sensors LIMIT 0" \
  an_zero_lit "SELECT asin(0) FROM sensors LIMIT 1" \
  an_one "SELECT asin(1) FROM sensors LIMIT 1" \
  an_neg "SELECT asin(-1) FROM sensors LIMIT 1" \
  an_half "SELECT asin(0.5) FROM sensors LIMIT 1" \
  an_neg0 "SELECT asin(-0.0) FROM sensors LIMIT 1" \
  an_two "SELECT asin(2) FROM sensors LIMIT 1" \
  an_null "SELECT asin(null) FROM sensors LIMIT 1" \
  an_id "SELECT asin(id) FROM sensors" \
  an_read "SELECT asin(reading) FROM sensors" \
  an_byte "SELECT asin(b) FROM sensors" \
  an_ts "SELECT asin(ts) FROM sensors LIMIT 1" \
  an_text "SELECT asin('0.5') FROM sensors LIMIT 1" \
  an_suffix "SELECT asin('1.5d') FROM sensors LIMIT 1" \
  an_ws "SELECT asin(' 1') FROM sensors LIMIT 1" \
  an_nan "SELECT asin('NaN') FROM sensors LIMIT 1" \
  an_case "SELECT ASIN(0) FROM sensors LIMIT 1" \
  an_note "SELECT asin(note) FROM sensors WHERE id = 2" \
  an_where "SELECT asin(id) FROM sensors WHERE id = 1" \
  an_order "SELECT asin(id) FROM sensors ORDER BY asin(id)" \
  an_zero "SELECT asin(id) FROM sensors LIMIT 0" \
  an_ch0 "SELECT asin(ch) FROM sensors LIMIT 0" \
  ac_zero_lit "SELECT acos(0) FROM sensors LIMIT 1" \
  ac_one "SELECT acos(1) FROM sensors LIMIT 1" \
  ac_neg "SELECT acos(-1) FROM sensors LIMIT 1" \
  ac_half "SELECT acos(0.5) FROM sensors LIMIT 1" \
  ac_neg0 "SELECT acos(-0.0) FROM sensors LIMIT 1" \
  ac_two "SELECT acos(2) FROM sensors LIMIT 1" \
  ac_null "SELECT acos(null) FROM sensors LIMIT 1" \
  ac_id "SELECT acos(id) FROM sensors" \
  ac_read "SELECT acos(reading) FROM sensors" \
  ac_byte "SELECT acos(b) FROM sensors" \
  ac_ts "SELECT acos(ts) FROM sensors LIMIT 1" \
  ac_text "SELECT acos('0.5') FROM sensors LIMIT 1" \
  ac_suffix "SELECT acos('1.5d') FROM sensors LIMIT 1" \
  ac_ws "SELECT acos(' 1') FROM sensors LIMIT 1" \
  ac_nan "SELECT acos('NaN') FROM sensors LIMIT 1" \
  ac_case "SELECT ACOS(1) FROM sensors LIMIT 1" \
  ac_note "SELECT acos(note) FROM sensors WHERE id = 2" \
  ac_where "SELECT acos(id) FROM sensors WHERE id = 1" \
  ac_order "SELECT acos(id) FROM sensors ORDER BY acos(id)" \
  ac_zero "SELECT acos(id) FROM sensors LIMIT 0" \
  ac_ch0 "SELECT acos(ch) FROM sensors LIMIT 0" \
  at_zero_lit "SELECT atan(0) FROM sensors LIMIT 1" \
  at_one "SELECT atan(1) FROM sensors LIMIT 1" \
  at_neg "SELECT atan(-1) FROM sensors LIMIT 1" \
  at_half "SELECT atan(0.5) FROM sensors LIMIT 1" \
  at_neg0 "SELECT atan(-0.0) FROM sensors LIMIT 1" \
  at_two "SELECT atan(2) FROM sensors LIMIT 1" \
  at_null "SELECT atan(null) FROM sensors LIMIT 1" \
  at_id "SELECT atan(id) FROM sensors" \
  at_read "SELECT atan(reading) FROM sensors" \
  at_byte "SELECT atan(b) FROM sensors" \
  at_ts "SELECT atan(ts) FROM sensors LIMIT 1" \
  at_text "SELECT atan('0.5') FROM sensors LIMIT 1" \
  at_suffix "SELECT atan('1.5d') FROM sensors LIMIT 1" \
  at_ws "SELECT atan(' 1') FROM sensors LIMIT 1" \
  at_nan "SELECT atan('NaN') FROM sensors LIMIT 1" \
  at_case "SELECT ATAN(1) FROM sensors LIMIT 1" \
  at_note "SELECT atan(note) FROM sensors WHERE id = 2" \
  at_where "SELECT atan(id) FROM sensors WHERE id = 1" \
  at_order "SELECT atan(id) FROM sensors ORDER BY atan(id)" \
  at_zero "SELECT atan(id) FROM sensors LIMIT 0" \
  at_ch0 "SELECT atan(ch) FROM sensors LIMIT 0" \
  a2_zero "SELECT atan2(0, 1) FROM sensors LIMIT 1" \
  a2_pi "SELECT atan2(0, -1) FROM sensors LIMIT 1" \
  a2_neg0 "SELECT atan2(-0.0, 1) FROM sensors LIMIT 1" \
  a2_posx "SELECT atan2(0, -0.0) FROM sensors LIMIT 1" \
  a2_negpi "SELECT atan2(-0.0, -0.0) FROM sensors LIMIT 1" \
  a2_half "SELECT atan2(1, 0) FROM sensors LIMIT 1" \
  a2_nhalf "SELECT atan2(-1, 0) FROM sensors LIMIT 1" \
  a2_origin "SELECT atan2(0, 0) FROM sensors LIMIT 1" \
  a2_quad "SELECT atan2(0.5, 0.5) FROM sensors LIMIT 1" \
  a2_nully "SELECT atan2(null, 1) FROM sensors LIMIT 1" \
  a2_nullx "SELECT atan2(1, null) FROM sensors LIMIT 1" \
  a2_id "SELECT atan2(id, 1) FROM sensors" \
  a2_read "SELECT atan2(reading, id) FROM sensors" \
  a2_ts "SELECT atan2(ts, 1) FROM sensors LIMIT 1" \
  a2_text "SELECT atan2('0.5', '1') FROM sensors LIMIT 1" \
  a2_suffix "SELECT atan2('1.5d', 1) FROM sensors LIMIT 1" \
  a2_ws "SELECT atan2(' 1', 1) FROM sensors LIMIT 1" \
  a2_nan "SELECT atan2('NaN', 1) FROM sensors LIMIT 1" \
  a2_case "SELECT ATAN2(0, 1) FROM sensors LIMIT 1" \
  a2_note "SELECT atan2(note, 1) FROM sensors WHERE id = 2" \
  a2_where "SELECT atan2(id, 1) FROM sensors WHERE id = 1" \
  a2_order "SELECT atan2(id, 1) FROM sensors ORDER BY atan2(id, 1)" \
  a2_lim0 "SELECT atan2(id, 1) FROM sensors LIMIT 0" \
  a2_ch0 "SELECT atan2(ch, 1) FROM sensors LIMIT 0" \
  dg_zero "SELECT degrees(0) FROM sensors LIMIT 1" \
  dg_one "SELECT degrees(1) FROM sensors LIMIT 1" \
  dg_neg "SELECT degrees(-1) FROM sensors LIMIT 1" \
  dg_half "SELECT degrees(0.5) FROM sensors LIMIT 1" \
  dg_neg0 "SELECT degrees(-0.0) FROM sensors LIMIT 1" \
  dg_pi "SELECT degrees(3.141592653589793) FROM sensors LIMIT 1" \
  dg_right "SELECT degrees(1.5707963267948966) FROM sensors LIMIT 1" \
  dg_two "SELECT degrees(2) FROM sensors LIMIT 1" \
  dg_null "SELECT degrees(null) FROM sensors LIMIT 1" \
  dg_id "SELECT degrees(id) FROM sensors" \
  dg_read "SELECT degrees(reading) FROM sensors" \
  dg_score "SELECT degrees(score) FROM sensors" \
  dg_byte "SELECT degrees(b) FROM sensors" \
  dg_short "SELECT degrees(code) FROM sensors" \
  dg_flags "SELECT degrees(flags) FROM sensors" \
  dg_text "SELECT degrees('1') FROM sensors LIMIT 1" \
  dg_suffix "SELECT degrees('1.5d') FROM sensors LIMIT 1" \
  dg_ws "SELECT degrees(' 1') FROM sensors LIMIT 1" \
  dg_nan "SELECT degrees('NaN') FROM sensors LIMIT 1" \
  dg_case "SELECT DEGREES(1) FROM sensors LIMIT 1" \
  dg_note "SELECT degrees(note) FROM sensors WHERE id = 2" \
  dg_where "SELECT degrees(id) FROM sensors WHERE id = 1" \
  dg_order "SELECT degrees(id) FROM sensors ORDER BY degrees(id)" \
  dg_lim0 "SELECT degrees(id) FROM sensors LIMIT 0" \
  dg_ch0 "SELECT degrees(ch) FROM sensors LIMIT 0" \
  ra_zero "SELECT radians(0) FROM sensors LIMIT 1" \
  ra_one "SELECT radians(1) FROM sensors LIMIT 1" \
  ra_neg "SELECT radians(-1) FROM sensors LIMIT 1" \
  ra_half "SELECT radians(0.5) FROM sensors LIMIT 1" \
  ra_neg0 "SELECT radians(-0.0) FROM sensors LIMIT 1" \
  ra_flat "SELECT radians(180) FROM sensors LIMIT 1" \
  ra_right "SELECT radians(90) FROM sensors LIMIT 1" \
  ra_two "SELECT radians(2) FROM sensors LIMIT 1" \
  ra_null "SELECT radians(null) FROM sensors LIMIT 1" \
  ra_id "SELECT radians(id) FROM sensors" \
  ra_read "SELECT radians(reading) FROM sensors" \
  ra_score "SELECT radians(score) FROM sensors" \
  ra_byte "SELECT radians(b) FROM sensors" \
  ra_short "SELECT radians(code) FROM sensors" \
  ra_flags "SELECT radians(flags) FROM sensors" \
  ra_text "SELECT radians('1') FROM sensors LIMIT 1" \
  ra_suffix "SELECT radians('1.5d') FROM sensors LIMIT 1" \
  ra_ws "SELECT radians(' 1') FROM sensors LIMIT 1" \
  ra_nan "SELECT radians('NaN') FROM sensors LIMIT 1" \
  ra_case "SELECT RADIANS(1) FROM sensors LIMIT 1" \
  ra_note "SELECT radians(note) FROM sensors WHERE id = 2" \
  ra_where "SELECT radians(id) FROM sensors WHERE id = 1" \
  ra_order "SELECT radians(id) FROM sensors ORDER BY radians(id)" \
  ra_lim0 "SELECT radians(id) FROM sensors LIMIT 0" \
  ra_ch0 "SELECT radians(ch) FROM sensors LIMIT 0" \
  ct_zero "SELECT cot(0) FROM sensors LIMIT 1" \
  ct_one "SELECT cot(1) FROM sensors LIMIT 1" \
  ct_neg "SELECT cot(-1) FROM sensors LIMIT 1" \
  ct_neg0 "SELECT cot(-0.0) FROM sensors LIMIT 1" \
  ct_half "SELECT cot(0.5) FROM sensors LIMIT 1" \
  ct_two "SELECT cot(2) FROM sensors LIMIT 1" \
  ct_null "SELECT cot(null) FROM sensors LIMIT 1" \
  ct_id "SELECT cot(id) FROM sensors" \
  ct_read "SELECT cot(reading) FROM sensors" \
  ct_score "SELECT cot(score) FROM sensors" \
  ct_byte "SELECT cot(b) FROM sensors" \
  ct_short "SELECT cot(code) FROM sensors" \
  ct_flags "SELECT cot(flags) FROM sensors" \
  ct_ts "SELECT cot(ts) FROM sensors LIMIT 1" \
  ct_text "SELECT cot('1') FROM sensors LIMIT 1" \
  ct_suffix "SELECT cot('1.5d') FROM sensors LIMIT 1" \
  ct_ws "SELECT cot(' 1') FROM sensors LIMIT 1" \
  ct_nan "SELECT cot('NaN') FROM sensors LIMIT 1" \
  ct_case "SELECT COT(1) FROM sensors LIMIT 1" \
  ct_note "SELECT cot(note) FROM sensors WHERE id = 2" \
  ct_where "SELECT cot(id) FROM sensors WHERE id = 1" \
  ct_order "SELECT cot(id) FROM sensors ORDER BY cot(id)" \
  ct_lim0 "SELECT cot(id) FROM sensors LIMIT 0" \
  ct_ch0 "SELECT cot(ch) FROM sensors LIMIT 0" \
  ty_int "SELECT typeof(1) FROM sensors LIMIT 1" \
  ty_imax "SELECT typeof(2147483647) FROM sensors LIMIT 1" \
  ty_long "SELECT typeof(2147483648) FROM sensors LIMIT 1" \
  ty_min "SELECT typeof(-2147483648) FROM sensors LIMIT 1" \
  ty_imin "SELECT typeof(-2147483647) FROM sensors LIMIT 1" \
  ty_dbl "SELECT typeof(1.5) FROM sensors LIMIT 1" \
  ty_null "SELECT typeof(null) FROM sensors LIMIT 1" \
  ty_char "SELECT typeof('A') FROM sensors LIMIT 1" \
  ty_str "SELECT typeof('ab') FROM sensors LIMIT 1" \
  ty_empty "SELECT typeof('') FROM sensors LIMIT 1" \
  ty_id "SELECT typeof(id) FROM sensors" \
  ty_read "SELECT typeof(reading) FROM sensors" \
  ty_score "SELECT typeof(score) FROM sensors" \
  ty_byte "SELECT typeof(b) FROM sensors" \
  ty_short "SELECT typeof(code) FROM sensors" \
  ty_flags "SELECT typeof(flags) FROM sensors" \
  ty_ts "SELECT typeof(ts) FROM sensors" \
  ty_qualified_ts "SELECT typeof(s.ts) FROM sensors AS s ORDER BY s.ts" \
  ty_json_qualified_tag "SELECT typeof(json_extract(s.tag, '$')) FROM sensors AS s ORDER BY s.ts" \
  ty_uuid_qualified_id "SELECT typeof(to_uuid(s.id, s.id)) FROM sensors AS s ORDER BY s.ts" \
  ty_geohash_qualified_reading "SELECT typeof(make_geohash(s.reading, 41.0, 5)) FROM sensors AS s ORDER BY s.ts" \
  ty_to_char_qualified_tag "SELECT typeof(to_char(from_base64(s.tag))) FROM sensors AS s ORDER BY s.ts" \
  ty_day "SELECT typeof(day) FROM sensors" \
  ty_ok "SELECT typeof(ok) FROM sensors" \
  ty_note "SELECT typeof(note) FROM sensors" \
  ty_loc "SELECT typeof(location) FROM sensors" \
  ty_tag "SELECT typeof(tag) FROM sensors" \
  ty_ch "SELECT typeof(ch) FROM sensors" \
  ty_case "SELECT TYPEOF(1) FROM sensors LIMIT 1" \
  ty_where "SELECT typeof(id) FROM sensors WHERE id = 1" \
  ty_order "SELECT typeof(id) FROM sensors ORDER BY typeof(id)" \
  ty_lim0 "SELECT typeof(id) FROM sensors LIMIT 0" \
  nt_ok "SELECT not(ok) FROM sensors" \
  no_alias_flags "SELECT not(s.ok) FROM sensors AS s ORDER BY s.ts" \
  nt_null "SELECT not(null) FROM sensors LIMIT 1" \
  nt_case "SELECT NOT(ok) FROM sensors LIMIT 1" \
  nt_where "SELECT not(ok) FROM sensors WHERE id = 1" \
  nt_order "SELECT not(ok) FROM sensors ORDER BY not(ok)" \
  nt_desc "SELECT not(ok) FROM sensors ORDER BY not(ok) DESC" \
  nt_lim0 "SELECT not(ok) FROM sensors LIMIT 0" \
  nt_last "SELECT not(1, ok) FROM sensors" \
  nt_ignore "SELECT not(missing, ok) FROM sensors" \
  nt_const "SELECT not(ok, null) FROM sensors" \
  sd_read "SELECT stddev(reading) FROM sensors" \
  sd_id "SELECT stddev(id) FROM sensors" \
  sd_score "SELECT stddev(score) FROM sensors" \
  sd_byte "SELECT stddev(b) FROM sensors" \
  sd_short "SELECT stddev(code) FROM sensors" \
  sd_flags "SELECT stddev(flags) FROM sensors" \
  sd_ts "SELECT stddev(ts) FROM sensors" \
  sd_one "SELECT stddev(reading) FROM sensors WHERE id = 1" \
  sd_none "SELECT stddev(reading) FROM sensors WHERE id > 100" \
  sd_neg "SELECT stddev(reading) FROM sensors WHERE id = -1" \
  sd_case "SELECT STDDEV(reading) FROM sensors" \
  sd_lim0 "SELECT stddev(reading) FROM sensors LIMIT 0" \
  sd_grp "SELECT stddev(reading) FROM sensors GROUP BY location ORDER BY location" \
  sd_grp_id "SELECT stddev(id) FROM sensors GROUP BY location ORDER BY location" \
  sd_where "SELECT stddev(reading) FROM sensors WHERE location = 'madrid'" \
  vr_read "SELECT variance(reading) FROM sensors" \
  vr_id "SELECT variance(id) FROM sensors" \
  vr_score "SELECT variance(score) FROM sensors" \
  vr_byte "SELECT variance(b) FROM sensors" \
  vr_flags "SELECT variance(flags) FROM sensors" \
  vr_one "SELECT variance(reading) FROM sensors WHERE id = 1" \
  vr_none "SELECT variance(reading) FROM sensors WHERE id > 100" \
  vr_neg "SELECT variance(reading) FROM sensors WHERE id = -1" \
  vr_case "SELECT VARIANCE(reading) FROM sensors" \
  vr_lim0 "SELECT variance(reading) FROM sensors LIMIT 0" \
  vr_grp "SELECT variance(reading) FROM sensors GROUP BY location ORDER BY location" \
  vr_grp_id "SELECT variance(id) FROM sensors GROUP BY location ORDER BY location" \
  vr_where "SELECT variance(reading) FROM sensors WHERE location = 'madrid'" \
  vp_read "SELECT var_pop(reading) FROM sensors" \
  vp_id "SELECT var_pop(id) FROM sensors" \
  vp_score "SELECT var_pop(score) FROM sensors" \
  vp_byte "SELECT var_pop(b) FROM sensors" \
  vp_flags "SELECT var_pop(flags) FROM sensors" \
  vp_one "SELECT var_pop(reading) FROM sensors WHERE id = 1" \
  vp_none "SELECT var_pop(reading) FROM sensors WHERE id > 100" \
  vp_neg "SELECT var_pop(reading) FROM sensors WHERE id = -1" \
  vp_case "SELECT VAR_POP(reading) FROM sensors" \
  vp_lim0 "SELECT var_pop(reading) FROM sensors LIMIT 0" \
  vp_grp "SELECT var_pop(reading) FROM sensors GROUP BY location ORDER BY location" \
  vp_grp_id "SELECT var_pop(id) FROM sensors GROUP BY location ORDER BY location" \
  vp_where "SELECT var_pop(reading) FROM sensors WHERE location = 'madrid'" \
  dp_read "SELECT stddev_pop(reading) FROM sensors" \
  dp_id "SELECT stddev_pop(id) FROM sensors" \
  dp_score "SELECT stddev_pop(score) FROM sensors" \
  dp_byte "SELECT stddev_pop(b) FROM sensors" \
  dp_code "SELECT stddev_pop(code) FROM sensors" \
  dp_flags "SELECT stddev_pop(flags) FROM sensors" \
  dp_ts "SELECT stddev_pop(ts) FROM sensors" \
  dp_one "SELECT stddev_pop(reading) FROM sensors WHERE id = 1" \
  dp_none "SELECT stddev_pop(reading) FROM sensors WHERE id > 100" \
  dp_neg "SELECT stddev_pop(reading) FROM sensors WHERE id = -1" \
  dp_case "SELECT STDDEV_POP(reading) FROM sensors" \
  dp_lim0 "SELECT stddev_pop(reading) FROM sensors LIMIT 0" \
  dp_grp "SELECT stddev_pop(reading) FROM sensors GROUP BY location ORDER BY location" \
  dp_grp_id "SELECT stddev_pop(id) FROM sensors GROUP BY location ORDER BY location" \
  dp_where "SELECT stddev_pop(reading) FROM sensors WHERE location = 'madrid'" \
  ks_read "SELECT ksum(reading) FROM sensors" \
  ks_id "SELECT ksum(id) FROM sensors" \
  ks_score "SELECT ksum(score) FROM sensors" \
  ks_byte "SELECT ksum(b) FROM sensors" \
  ks_code "SELECT ksum(code) FROM sensors" \
  ks_flags "SELECT ksum(flags) FROM sensors" \
  ks_one "SELECT ksum(reading) FROM sensors WHERE id = 1" \
  ks_none "SELECT ksum(reading) FROM sensors WHERE id > 100" \
  ks_neg "SELECT ksum(reading) FROM sensors WHERE id = -1" \
  ks_case "SELECT KSUM(reading) FROM sensors" \
  ks_lim0 "SELECT ksum(reading) FROM sensors LIMIT 0" \
  ks_grp "SELECT ksum(reading) FROM sensors GROUP BY location ORDER BY location" \
  ks_grp_id "SELECT ksum(id) FROM sensors GROUP BY location ORDER BY location" \
  ks_where "SELECT ksum(reading) FROM sensors WHERE location = 'madrid'" \
  ns_read "SELECT nsum(reading) FROM sensors" \
  ns_id "SELECT nsum(id) FROM sensors" \
  ns_score "SELECT nsum(score) FROM sensors" \
  ns_byte "SELECT nsum(b) FROM sensors" \
  ns_code "SELECT nsum(code) FROM sensors" \
  ns_flags "SELECT nsum(flags) FROM sensors" \
  ns_one "SELECT nsum(reading) FROM sensors WHERE id = 1" \
  ns_none "SELECT nsum(reading) FROM sensors WHERE id > 100" \
  ns_neg "SELECT nsum(reading) FROM sensors WHERE id = -1" \
  ns_case "SELECT NSUM(reading) FROM sensors" \
  ns_lim0 "SELECT nsum(reading) FROM sensors LIMIT 0" \
  ns_grp "SELECT nsum(reading) FROM sensors GROUP BY location ORDER BY location" \
  ns_grp_id "SELECT nsum(id) FROM sensors GROUP BY location ORDER BY location" \
  ns_where "SELECT nsum(reading) FROM sensors WHERE location = 'madrid'" \
  ap_id "SELECT approx_count_distinct(id) FROM sensors" \
  ap_flags "SELECT approx_count_distinct(flags) FROM sensors" \
  ap_code "SELECT approx_count_distinct(code) FROM sensors" \
  ap_byte "SELECT approx_count_distinct(b) FROM sensors" \
  ap_ts "SELECT approx_count_distinct(ts) FROM sensors" \
  ap_day "SELECT approx_count_distinct(day) FROM sensors" \
  ap_location "SELECT approx_count_distinct(location) FROM sensors" \
  ap_one "SELECT approx_count_distinct(id) FROM sensors WHERE id = 1" \
  ap_none "SELECT approx_count_distinct(id) FROM sensors WHERE id > 100" \
  ap_neg "SELECT approx_count_distinct(id) FROM sensors WHERE id = -1" \
  ap_null "SELECT approx_count_distinct(id) FROM sensors WHERE id = NULL" \
  ap_case "SELECT APPROX_COUNT_DISTINCT(id) FROM sensors" \
  ap_lim0 "SELECT approx_count_distinct(id) FROM sensors LIMIT 0" \
  ap_grp "SELECT approx_count_distinct(id) FROM sensors GROUP BY location ORDER BY location" \
  ap_where "SELECT approx_count_distinct(id) FROM sensors WHERE location = 'madrid'" \
  ap_p14 "SELECT approx_count_distinct(id, 14) FROM sensors" \
  ap_p4 "SELECT approx_count_distinct(id, 4) FROM sensors" \
  sa_note "SELECT string_agg(note, ',') FROM sensors" \
  sa_tag "SELECT string_agg(tag, ',') FROM sensors" \
  sa_location "SELECT string_agg(location, ',') FROM sensors" \
  sa_ch "SELECT string_agg(ch, ',') FROM sensors" \
  sa_one "SELECT string_agg(note, ',') FROM sensors WHERE id = 1" \
  sa_none "SELECT string_agg(note, ',') FROM sensors WHERE id > 100" \
  sa_neg "SELECT string_agg(note, ',') FROM sensors WHERE id = -1" \
  sa_empty "SELECT string_agg(note, ',') FROM sensors WHERE note = ''" \
  sa_case "SELECT STRING_AGG(note, ',') FROM sensors" \
  sa_lim0 "SELECT string_agg(note, ',') FROM sensors LIMIT 0" \
  sa_grp "SELECT string_agg(note, ',') FROM sensors GROUP BY location ORDER BY location" \
  sa_pipe "SELECT string_agg(note, '|') FROM sensors" \
  sa_beta "SELECT string_agg(note, 'β') FROM sensors" \
  sa_nul "SELECT string_agg(note, '') FROM sensors" \
  sa_nullsep "SELECT string_agg(note, null) FROM sensors" \
  cp_read "SELECT covar_pop(reading, score) FROM sensors" \
  cp_id "SELECT covar_pop(reading, id) FROM sensors" \
  cp_flags "SELECT covar_pop(id, flags) FROM sensors" \
  cp_byte "SELECT covar_pop(b, code) FROM sensors" \
  cp_score "SELECT covar_pop(score, flags) FROM sensors" \
  cp_ts "SELECT covar_pop(ts, id) FROM sensors" \
  cp_code "SELECT covar_pop(flags, code) FROM sensors" \
  cp_one "SELECT covar_pop(reading, score) FROM sensors WHERE id = 1" \
  cp_none "SELECT covar_pop(reading, score) FROM sensors WHERE id > 100" \
  cp_neg "SELECT covar_pop(reading, score) FROM sensors WHERE id = -1" \
  cp_null "SELECT covar_pop(reading, score) FROM sensors WHERE id = NULL" \
  cp_case "SELECT COVAR_POP(reading, score) FROM sensors" \
  cp_lim0 "SELECT covar_pop(reading, score) FROM sensors LIMIT 0" \
  cp_grp "SELECT covar_pop(reading, score) FROM sensors GROUP BY location ORDER BY location" \
  cp_grp_id "SELECT covar_pop(reading, id) FROM sensors GROUP BY location ORDER BY location" \
  cp_where "SELECT covar_pop(reading, score) FROM sensors WHERE location = 'madrid'" \
  cm_read "SELECT covar_samp(reading, score) FROM sensors" \
  cm_id "SELECT covar_samp(reading, id) FROM sensors" \
  cm_flags "SELECT covar_samp(id, flags) FROM sensors" \
  cm_byte "SELECT covar_samp(b, code) FROM sensors" \
  cm_score "SELECT covar_samp(score, flags) FROM sensors" \
  cm_ts "SELECT covar_samp(ts, id) FROM sensors" \
  cm_code "SELECT covar_samp(flags, code) FROM sensors" \
  cm_one "SELECT covar_samp(reading, score) FROM sensors WHERE id = 1" \
  cm_none "SELECT covar_samp(reading, score) FROM sensors WHERE id > 100" \
  cm_neg "SELECT covar_samp(reading, score) FROM sensors WHERE id = -1" \
  cm_null "SELECT covar_samp(reading, score) FROM sensors WHERE id = NULL" \
  cm_case "SELECT COVAR_SAMP(reading, score) FROM sensors" \
  cm_lim0 "SELECT covar_samp(reading, score) FROM sensors LIMIT 0" \
  cm_grp "SELECT covar_samp(reading, score) FROM sensors GROUP BY location ORDER BY location" \
  cm_grp_id "SELECT covar_samp(reading, id) FROM sensors GROUP BY location ORDER BY location" \
  cm_where "SELECT covar_samp(reading, score) FROM sensors WHERE location = 'madrid'" \
  cr_read "SELECT corr(reading, score) FROM sensors" \
  cr_id "SELECT corr(reading, id) FROM sensors" \
  cr_flags "SELECT corr(id, flags) FROM sensors" \
  cr_byte "SELECT corr(b, code) FROM sensors" \
  cr_score "SELECT corr(score, flags) FROM sensors" \
  cr_ts "SELECT corr(ts, id) FROM sensors" \
  cr_day "SELECT corr(day, id) FROM sensors" \
  cr_code "SELECT corr(flags, code) FROM sensors" \
  cr_one "SELECT corr(reading, score) FROM sensors WHERE id = 1" \
  cr_none "SELECT corr(reading, score) FROM sensors WHERE id > 100" \
  cr_neg "SELECT corr(reading, score) FROM sensors WHERE id = -1" \
  cr_null "SELECT corr(reading, score) FROM sensors WHERE id = NULL" \
  cr_case "SELECT CORR(reading, score) FROM sensors" \
  cr_lim0 "SELECT corr(reading, score) FROM sensors LIMIT 0" \
  cr_grp "SELECT corr(reading, score) FROM sensors GROUP BY location ORDER BY location" \
  cr_grp_id "SELECT corr(reading, id) FROM sensors GROUP BY location ORDER BY location" \
  cr_where "SELECT corr(reading, score) FROM sensors WHERE location = 'madrid'" \
  rs_read "SELECT regr_slope(reading, score) FROM sensors" \
  rs_id "SELECT regr_slope(reading, id) FROM sensors" \
  rs_flags "SELECT regr_slope(id, flags) FROM sensors" \
  rs_byte "SELECT regr_slope(b, code) FROM sensors" \
  rs_score "SELECT regr_slope(score, flags) FROM sensors" \
  rs_ts "SELECT regr_slope(ts, id) FROM sensors" \
  rs_one "SELECT regr_slope(reading, score) FROM sensors WHERE id = 1" \
  rs_none "SELECT regr_slope(reading, score) FROM sensors WHERE id > 100" \
  rs_neg "SELECT regr_slope(reading, score) FROM sensors WHERE id = -1" \
  rs_null "SELECT regr_slope(reading, score) FROM sensors WHERE id = NULL" \
  rs_case "SELECT REGR_SLOPE(reading, score) FROM sensors" \
  rs_lim0 "SELECT regr_slope(reading, score) FROM sensors LIMIT 0" \
  rs_grp "SELECT regr_slope(reading, score) FROM sensors GROUP BY location ORDER BY location" \
  rs_grp_id "SELECT regr_slope(reading, id) FROM sensors GROUP BY location ORDER BY location" \
  rs_where "SELECT regr_slope(reading, score) FROM sensors WHERE location = 'madrid'" \
  ri_read "SELECT regr_intercept(reading, score) FROM sensors" \
  ri_id "SELECT regr_intercept(reading, id) FROM sensors" \
  ri_flags "SELECT regr_intercept(id, flags) FROM sensors" \
  ri_byte "SELECT regr_intercept(b, code) FROM sensors" \
  ri_score "SELECT regr_intercept(score, flags) FROM sensors" \
  ri_code "SELECT regr_intercept(flags, code) FROM sensors" \
  ri_one "SELECT regr_intercept(reading, score) FROM sensors WHERE id = 1" \
  ri_none "SELECT regr_intercept(reading, score) FROM sensors WHERE id > 100" \
  ri_neg "SELECT regr_intercept(reading, score) FROM sensors WHERE id = -1" \
  ri_null "SELECT regr_intercept(reading, score) FROM sensors WHERE id = NULL" \
  ri_case "SELECT REGR_INTERCEPT(reading, score) FROM sensors" \
  ri_lim0 "SELECT regr_intercept(reading, score) FROM sensors LIMIT 0" \
  ri_grp "SELECT regr_intercept(reading, score) FROM sensors GROUP BY location ORDER BY location" \
  ri_grp_id "SELECT regr_intercept(reading, id) FROM sensors GROUP BY location ORDER BY location" \
  ri_where "SELECT regr_intercept(reading, score) FROM sensors WHERE location = 'madrid'" \
  r2_read "SELECT regr_r2(reading, score) FROM sensors" \
  r2_id "SELECT regr_r2(reading, id) FROM sensors" \
  r2_flags "SELECT regr_r2(id, flags) FROM sensors" \
  r2_byte "SELECT regr_r2(b, code) FROM sensors" \
  r2_score "SELECT regr_r2(score, flags) FROM sensors" \
  r2_ts "SELECT regr_r2(ts, id) FROM sensors" \
  r2_day "SELECT regr_r2(day, id) FROM sensors" \
  r2_code "SELECT regr_r2(flags, code) FROM sensors" \
  r2_one "SELECT regr_r2(reading, score) FROM sensors WHERE id = 1" \
  r2_none "SELECT regr_r2(reading, score) FROM sensors WHERE id > 100" \
  r2_neg "SELECT regr_r2(reading, score) FROM sensors WHERE id = -1" \
  r2_null "SELECT regr_r2(reading, score) FROM sensors WHERE id = NULL" \
  r2_case "SELECT REGR_R2(reading, score) FROM sensors" \
  r2_lim0 "SELECT regr_r2(reading, score) FROM sensors LIMIT 0" \
  r2_grp "SELECT regr_r2(reading, score) FROM sensors GROUP BY location ORDER BY location" \
  r2_grp_id "SELECT regr_r2(reading, id) FROM sensors GROUP BY location ORDER BY location" \
  r2_where "SELECT regr_r2(reading, score) FROM sensors WHERE location = 'madrid'" \
  ss_read "SELECT stddev_samp(reading) FROM sensors" \
  ss_score "SELECT stddev_samp(score) FROM sensors" \
  ss_id "SELECT stddev_samp(id) FROM sensors" \
  ss_flags "SELECT stddev_samp(flags) FROM sensors" \
  ss_byte "SELECT stddev_samp(b) FROM sensors" \
  ss_code "SELECT stddev_samp(code) FROM sensors" \
  ss_ts "SELECT stddev_samp(ts) FROM sensors" \
  ss_one "SELECT stddev_samp(reading) FROM sensors WHERE id = 1" \
  ss_none "SELECT stddev_samp(reading) FROM sensors WHERE id > 100" \
  ss_neg "SELECT stddev_samp(reading) FROM sensors WHERE id = -1" \
  ss_case "SELECT STDDEV_SAMP(reading) FROM sensors" \
  ss_lim0 "SELECT stddev_samp(reading) FROM sensors LIMIT 0" \
  ss_grp "SELECT stddev_samp(reading) FROM sensors GROUP BY location ORDER BY location" \
  vs_read "SELECT var_samp(reading) FROM sensors" \
  vs_score "SELECT var_samp(score) FROM sensors" \
  vs_id "SELECT var_samp(id) FROM sensors" \
  vs_flags "SELECT var_samp(flags) FROM sensors" \
  vs_byte "SELECT var_samp(b) FROM sensors" \
  vs_one "SELECT var_samp(reading) FROM sensors WHERE id = 1" \
  vs_none "SELECT var_samp(reading) FROM sensors WHERE id > 100" \
  vs_neg "SELECT var_samp(reading) FROM sensors WHERE id = -1" \
  vs_case "SELECT VAR_SAMP(reading) FROM sensors" \
  vs_lim0 "SELECT var_samp(reading) FROM sensors LIMIT 0" \
  vs_grp "SELECT var_samp(reading) FROM sensors GROUP BY location ORDER BY location" \
  ba_ok "SELECT bool_and(ok) FROM sensors" \
  ba_one "SELECT bool_and(ok) FROM sensors WHERE id = 1" \
  ba_none "SELECT bool_and(ok) FROM sensors WHERE id > 100" \
  ba_neg "SELECT bool_and(ok) FROM sensors WHERE id = -1" \
  ba_case "SELECT BOOL_AND(ok) FROM sensors" \
  ba_lim0 "SELECT bool_and(ok) FROM sensors LIMIT 0" \
  ba_mad "SELECT bool_and(ok) FROM sensors WHERE location = 'madrid'" \
  ba_grp "SELECT bool_and(ok) FROM sensors GROUP BY location ORDER BY location" \
  bo_ok "SELECT bool_or(ok) FROM sensors" \
  bo_one "SELECT bool_or(ok) FROM sensors WHERE id = 1" \
  bo_none "SELECT bool_or(ok) FROM sensors WHERE id > 100" \
  bo_neg "SELECT bool_or(ok) FROM sensors WHERE id = -1" \
  bo_case "SELECT BOOL_OR(ok) FROM sensors" \
  bo_lim0 "SELECT bool_or(ok) FROM sensors LIMIT 0" \
  bo_mad "SELECT bool_or(ok) FROM sensors WHERE location = 'madrid'" \
  bo_grp "SELECT bool_or(ok) FROM sensors GROUP BY location ORDER BY location" \
  fn_note "SELECT first_not_null(note) FROM sensors" \
  fn_id "SELECT first_not_null(id) FROM sensors" \
  fn_read "SELECT first_not_null(reading) FROM sensors" \
  fn_score "SELECT first_not_null(score) FROM sensors" \
  fn_flags "SELECT first_not_null(flags) FROM sensors" \
  fn_byte "SELECT first_not_null(b) FROM sensors" \
  fn_code "SELECT first_not_null(code) FROM sensors" \
  fn_ch "SELECT first_not_null(ch) FROM sensors" \
  fn_loc "SELECT first_not_null(location) FROM sensors" \
  fn_tag "SELECT first_not_null(tag) FROM sensors" \
  fn_day "SELECT first_not_null(day) FROM sensors" \
  fn_ts "SELECT first_not_null(ts) FROM sensors" \
  fn_empty "SELECT first_not_null(note) FROM sensors WHERE id = NULL" \
  fn_nullid "SELECT first_not_null(id) FROM sensors WHERE id = NULL" \
  fn_none "SELECT first_not_null(note) FROM sensors WHERE id > 100" \
  fn_neg "SELECT first_not_null(note) FROM sensors WHERE id = -1" \
  fn_case "SELECT FIRST_NOT_NULL(note) FROM sensors" \
  fn_lim0 "SELECT first_not_null(note) FROM sensors LIMIT 0" \
  fn_grp "SELECT first_not_null(note) FROM sensors GROUP BY location ORDER BY location" \
  fn_grp_id "SELECT first_not_null(id) FROM sensors GROUP BY location ORDER BY location" \
  lz_note "SELECT last_not_null(note) FROM sensors" \
  lz_id "SELECT last_not_null(id) FROM sensors" \
  lz_read "SELECT last_not_null(reading) FROM sensors" \
  lz_score "SELECT last_not_null(score) FROM sensors" \
  lz_flags "SELECT last_not_null(flags) FROM sensors" \
  lz_byte "SELECT last_not_null(b) FROM sensors" \
  lz_code "SELECT last_not_null(code) FROM sensors" \
  lz_ch "SELECT last_not_null(ch) FROM sensors" \
  lz_loc "SELECT last_not_null(location) FROM sensors" \
  lz_tag "SELECT last_not_null(tag) FROM sensors" \
  lz_day "SELECT last_not_null(day) FROM sensors" \
  lz_ts "SELECT last_not_null(ts) FROM sensors" \
  lz_empty "SELECT last_not_null(note) FROM sensors WHERE id = NULL" \
  lz_nullid "SELECT last_not_null(id) FROM sensors WHERE id = NULL" \
  lz_none "SELECT last_not_null(note) FROM sensors WHERE id > 100" \
  lz_neg "SELECT last_not_null(note) FROM sensors WHERE id = -1" \
  lz_case "SELECT LAST_NOT_NULL(note) FROM sensors" \
  lz_lim0 "SELECT last_not_null(note) FROM sensors LIMIT 0" \
  lz_grp "SELECT last_not_null(note) FROM sensors GROUP BY location ORDER BY location" \
  lz_grp_id "SELECT last_not_null(id) FROM sensors GROUP BY location ORDER BY location" \
  bw_flags "SELECT bit_and(flags) FROM sensors" \
  bw_id "SELECT bit_and(id) FROM sensors" \
  bw_byte "SELECT bit_and(b) FROM sensors" \
  bw_code "SELECT bit_and(code) FROM sensors" \
  bw_one "SELECT bit_and(flags) FROM sensors WHERE id = 1" \
  bw_none "SELECT bit_and(flags) FROM sensors WHERE id > 100" \
  bw_byte0 "SELECT bit_and(b) FROM sensors WHERE id > 100" \
  bw_short0 "SELECT bit_and(code) FROM sensors WHERE id > 100" \
  bw_ch0 "SELECT bit_and(ch) FROM sensors WHERE id > 100" \
  bw_nullid "SELECT bit_and(id) FROM sensors WHERE id = NULL" \
  bw_neg "SELECT bit_and(id) FROM sensors WHERE id = -1" \
  bw_case "SELECT BIT_AND(flags) FROM sensors" \
  bw_lim0 "SELECT bit_and(flags) FROM sensors LIMIT 0" \
  bw_loc "SELECT bit_and(location) FROM sensors" \
  bw_loc_grp "SELECT bit_and(location) FROM sensors GROUP BY location ORDER BY location" \
  bw_day "SELECT bit_and(day) FROM sensors" \
  bw_ts "SELECT bit_and(ts) FROM sensors" \
  bw_grp "SELECT bit_and(flags) FROM sensors GROUP BY location ORDER BY location" \
  bw_grp_id "SELECT bit_and(id) FROM sensors GROUP BY location ORDER BY location" \
  br_flags "SELECT bit_or(flags) FROM sensors" \
  br_id "SELECT bit_or(id) FROM sensors" \
  br_byte "SELECT bit_or(b) FROM sensors" \
  br_code "SELECT bit_or(code) FROM sensors" \
  br_one "SELECT bit_or(flags) FROM sensors WHERE id = 1" \
  br_none "SELECT bit_or(flags) FROM sensors WHERE id > 100" \
  br_byte0 "SELECT bit_or(b) FROM sensors WHERE id > 100" \
  br_short0 "SELECT bit_or(code) FROM sensors WHERE id > 100" \
  br_ch0 "SELECT bit_or(ch) FROM sensors WHERE id > 100" \
  br_nullid "SELECT bit_or(id) FROM sensors WHERE id = NULL" \
  br_neg "SELECT bit_or(id) FROM sensors WHERE id = -1" \
  br_case "SELECT BIT_OR(flags) FROM sensors" \
  br_lim0 "SELECT bit_or(flags) FROM sensors LIMIT 0" \
  br_loc "SELECT bit_or(location) FROM sensors" \
  br_loc_grp "SELECT bit_or(location) FROM sensors GROUP BY location ORDER BY location" \
  br_day "SELECT bit_or(day) FROM sensors" \
  br_ts "SELECT bit_or(ts) FROM sensors" \
  br_grp "SELECT bit_or(flags) FROM sensors GROUP BY location ORDER BY location" \
  br_grp_id "SELECT bit_or(id) FROM sensors GROUP BY location ORDER BY location" \
  bx_flags "SELECT bit_xor(flags) FROM sensors" \
  bx_id "SELECT bit_xor(id) FROM sensors" \
  bx_byte "SELECT bit_xor(b) FROM sensors" \
  bx_code "SELECT bit_xor(code) FROM sensors" \
  bx_one "SELECT bit_xor(flags) FROM sensors WHERE id = 1" \
  bx_none "SELECT bit_xor(flags) FROM sensors WHERE id > 100" \
  bx_byte0 "SELECT bit_xor(b) FROM sensors WHERE id > 100" \
  bx_short0 "SELECT bit_xor(code) FROM sensors WHERE id > 100" \
  bx_ch0 "SELECT bit_xor(ch) FROM sensors WHERE id > 100" \
  bx_nullid "SELECT bit_xor(id) FROM sensors WHERE id = NULL" \
  bx_neg "SELECT bit_xor(id) FROM sensors WHERE id = -1" \
  bx_case "SELECT BIT_XOR(flags) FROM sensors" \
  bx_lim0 "SELECT bit_xor(flags) FROM sensors LIMIT 0" \
  bx_loc "SELECT bit_xor(location) FROM sensors" \
  bx_loc_grp "SELECT bit_xor(location) FROM sensors GROUP BY location ORDER BY location" \
  bx_day "SELECT bit_xor(day) FROM sensors" \
  bx_ts "SELECT bit_xor(ts) FROM sensors" \
  bx_grp "SELECT bit_xor(flags) FROM sensors GROUP BY location ORDER BY location" \
  bx_grp_id "SELECT bit_xor(id) FROM sensors GROUP BY location ORDER BY location" \
  gm_read "SELECT geomean(reading) FROM sensors" \
  gm_one "SELECT geomean(reading) FROM sensors WHERE id = 1" \
  gm_none "SELECT geomean(reading) FROM sensors WHERE id > 100" \
  gm_score "SELECT geomean(score) FROM sensors WHERE id = 1" \
  gm_pos "SELECT geomean(score) FROM sensors WHERE score > 0" \
  gm_flags "SELECT geomean(flags) FROM sensors WHERE flags > 0" \
  gm_byte "SELECT geomean(b) FROM sensors WHERE b > 0" \
  gm_idpos "SELECT geomean(id) FROM sensors WHERE id > 0" \
  gm_grp "SELECT geomean(reading) FROM sensors GROUP BY location ORDER BY location" \
  gm_one_grp "SELECT geomean(score) FROM sensors WHERE id = 1 GROUP BY location ORDER BY location" \
  gm_lim0 "SELECT geomean(reading) FROM sensors LIMIT 0" \
  gm_case "SELECT GEOMEAN(reading) FROM sensors WHERE id = 1" \
  gm_day "SELECT geomean(day) FROM sensors" \
  gm_nullread "SELECT geomean(reading) FROM sensors WHERE id = 2" \
  gm_neg "SELECT geomean(score) FROM sensors WHERE id = 2" \
  gm_flag1 "SELECT geomean(flags) FROM sensors WHERE id = 1" \
  gm_byte1 "SELECT geomean(b) FROM sensors WHERE id = 1" \
  sk_flags "SELECT skewness(flags) FROM sensors" \
  sk_one "SELECT skewness(flags) FROM sensors WHERE id = 1" \
  sk_none "SELECT skewness(flags) FROM sensors WHERE id > 100" \
  sk_read "SELECT skewness(reading) FROM sensors" \
  sk_score "SELECT skewness(score) FROM sensors" \
  sk_byte "SELECT skewness(b) FROM sensors" \
  sk_code "SELECT skewness(code) FROM sensors" \
  sk_id "SELECT skewness(id) FROM sensors" \
  sk_idpos "SELECT skewness(id) FROM sensors WHERE id > 0" \
  sk_flagpos "SELECT skewness(flags) FROM sensors WHERE flags > 0" \
  sk_grp "SELECT skewness(flags) FROM sensors GROUP BY location ORDER BY location" \
  sk_read_grp "SELECT skewness(reading) FROM sensors GROUP BY location ORDER BY location" \
  sk_lim0 "SELECT skewness(flags) FROM sensors LIMIT 0" \
  sk_case "SELECT SKEWNESS(flags) FROM sensors" \
  sk_day "SELECT skewness(day) FROM sensors" \
  sk_ts "SELECT skewness(ts) FROM sensors" \
  me_loc "SELECT mode(location) FROM sensors" \
  me_one "SELECT mode(location) FROM sensors WHERE id = 1" \
  me_none "SELECT mode(location) FROM sensors WHERE id > 100" \
  me_lim0 "SELECT mode(location) FROM sensors LIMIT 0" \
  me_case "SELECT MODE(location) FROM sensors" \
  me_grp "SELECT mode(location) FROM sensors GROUP BY location ORDER BY location" \
  me_flag1 "SELECT mode(flags) FROM sensors WHERE id = 1" \
  me_id "SELECT mode(id) FROM sensors" \
  me_ok "SELECT mode(ok) FROM sensors" \
  me_ch "SELECT mode(ch) FROM sensors" \
  am_flags "SELECT approx_median(flags) FROM sensors" \
  am_one "SELECT approx_median(flags) FROM sensors WHERE id = 1" \
  am_none "SELECT approx_median(flags) FROM sensors WHERE id > 100" \
  am_pos "SELECT approx_median(flags) FROM sensors WHERE flags > 0" \
  am_forty "SELECT approx_median(flags) FROM sensors WHERE id = -1" \
  am_prec0 "SELECT approx_median(flags, 0) FROM sensors WHERE id = -1" \
  am_prec3 "SELECT approx_median(flags, 3) FROM sensors WHERE id = -1" \
  am_read "SELECT approx_median(reading) FROM sensors" \
  am_read1 "SELECT approx_median(reading) FROM sensors WHERE id = 1" \
  am_score1 "SELECT approx_median(score) FROM sensors WHERE id = 1" \
  am_grp "SELECT approx_median(flags) FROM sensors GROUP BY location ORDER BY location" \
  am_read_grp "SELECT approx_median(reading) FROM sensors GROUP BY location ORDER BY location" \
  am_lim0 "SELECT approx_median(flags) FROM sensors LIMIT 0" \
  am_case "SELECT APPROX_MEDIAN(flags) FROM sensors" \
  pc_flags "SELECT approx_percentile(flags, 0.5) FROM sensors" \
  pc_one "SELECT approx_percentile(flags, 0.5) FROM sensors WHERE id = 1" \
  pc_none "SELECT approx_percentile(flags, 0.5) FROM sensors WHERE id > 100" \
  pc_high "SELECT approx_percentile(flags, 1) FROM sensors" \
  pc_low "SELECT approx_percentile(flags, 0) FROM sensors" \
  pc_p25 "SELECT approx_percentile(flags, 0.25) FROM sensors" \
  pc_p75 "SELECT approx_percentile(flags, 0.75) FROM sensors" \
  pc_forty "SELECT approx_percentile(flags, 0.5) FROM sensors WHERE id = -1" \
  pc_prec0 "SELECT approx_percentile(flags, 0.5, 0) FROM sensors WHERE id = -1" \
  pc_prec3 "SELECT approx_percentile(flags, 0.5, 3) FROM sensors WHERE id = -1" \
  pc_prec1 "SELECT approx_percentile(flags, 0.5, 1) FROM sensors" \
  pc_pos "SELECT approx_percentile(flags, 0.5) FROM sensors WHERE flags > 0" \
  pc_read "SELECT approx_percentile(reading, 0.5) FROM sensors" \
  pc_read0 "SELECT approx_percentile(reading, 0) FROM sensors" \
  pc_read1p "SELECT approx_percentile(reading, 1) FROM sensors" \
  pc_read1 "SELECT approx_percentile(reading, 0.5) FROM sensors WHERE id = 1" \
  pc_score1 "SELECT approx_percentile(score, 0.5) FROM sensors WHERE id = 1" \
  pc_byte "SELECT approx_percentile(b, 0.5) FROM sensors WHERE b >= 0" \
  pc_code "SELECT approx_percentile(code, 0.5) FROM sensors WHERE code > 0" \
  pc_grp "SELECT approx_percentile(flags, 0.5) FROM sensors GROUP BY location ORDER BY location" \
  pc_read_grp "SELECT approx_percentile(reading, 0.5) FROM sensors GROUP BY location ORDER BY location" \
  pc_lim0 "SELECT approx_percentile(flags, 0.5) FROM sensors LIMIT 0" \
  pc_case "SELECT APPROX_PERCENTILE(flags, 0.5) FROM sensors" \
  ax_note "SELECT arg_max(note, flags) FROM sensors" \
  ax_one "SELECT arg_max(note, flags) FROM sensors WHERE id = 1" \
  ax_none "SELECT arg_max(note, flags) FROM sensors WHERE id > 100" \
  ax_pos "SELECT arg_max(note, flags) FROM sensors WHERE flags > 0" \
  ax_loc "SELECT arg_max(location, flags) FROM sensors" \
  ax_tag "SELECT arg_max(tag, flags) FROM sensors" \
  ax_ch "SELECT arg_max(ch, flags) FROM sensors" \
  ax_id "SELECT arg_max(id, flags) FROM sensors" \
  ax_byte "SELECT arg_max(b, flags) FROM sensors" \
  ax_code "SELECT arg_max(code, flags) FROM sensors" \
  ax_score "SELECT arg_max(score, flags) FROM sensors" \
  ax_read "SELECT arg_max(reading, flags) FROM sensors" \
  ax_day "SELECT arg_max(day, flags) FROM sensors" \
  ax_ts "SELECT arg_max(ts, flags) FROM sensors" \
  ax_flags_id "SELECT arg_max(flags, id) FROM sensors" \
  ax_note_id "SELECT arg_max(note, id) FROM sensors" \
  ax_note_read "SELECT arg_max(note, reading) FROM sensors" \
  ax_note_score "SELECT arg_max(note, score) FROM sensors" \
  ax_note_ts "SELECT arg_max(note, ts) FROM sensors" \
  ax_note_day "SELECT arg_max(note, day) FROM sensors" \
  ax_note_b "SELECT arg_max(note, b) FROM sensors" \
  ax_note_loc "SELECT arg_max(note, location) FROM sensors" \
  ax_grp "SELECT arg_max(note, flags) FROM sensors GROUP BY location ORDER BY location" \
  ax_lim0 "SELECT arg_max(note, flags) FROM sensors LIMIT 0" \
  ax_case "SELECT ARG_MAX(note, flags) FROM sensors" \
  ax_notecode "SELECT arg_max(note, code) FROM sensors" \
  ax_readmax "SELECT arg_max(reading, reading) FROM sensors" \
  ax_low "SELECT arg_max(note, reading) FROM sensors WHERE reading <= 0" \
  ax_locloc "SELECT arg_max(location, location) FROM sensors" \
  ax_same "SELECT arg_max(id, id) FROM sensors WHERE id = 1" \
  ax_flags_ts "SELECT arg_max(flags, ts) FROM sensors" \
  ax_flags_read "SELECT arg_max(flags, reading) FROM sensors" \
  ax_byte_ts "SELECT arg_max(b, ts) FROM sensors" \
  ax_ch_id "SELECT arg_max(ch, id) FROM sensors" \
  im_read "SELECT arg_min(reading, flags) FROM sensors" \
  im_one "SELECT arg_min(reading, flags) FROM sensors WHERE id = 1" \
  im_none "SELECT arg_min(reading, flags) FROM sensors WHERE id > 100" \
  im_pos "SELECT arg_min(reading, flags) FROM sensors WHERE flags > 0" \
  im_score "SELECT arg_min(score, flags) FROM sensors" \
  im_byte "SELECT arg_min(b, flags) FROM sensors" \
  im_code "SELECT arg_min(code, flags) FROM sensors" \
  im_id "SELECT arg_min(id, flags) FROM sensors" \
  im_flags "SELECT arg_min(flags, flags) FROM sensors" \
  im_flags_id "SELECT arg_min(flags, id) FROM sensors" \
  im_same "SELECT arg_min(id, id) FROM sensors WHERE id = 1" \
  im_id_ts "SELECT arg_min(id, ts) FROM sensors" \
  im_flags_ts "SELECT arg_min(flags, ts) FROM sensors" \
  im_flags_read "SELECT arg_min(flags, reading) FROM sensors" \
  im_byte_ts "SELECT arg_min(b, ts) FROM sensors" \
  im_byte_id "SELECT arg_min(b, id) FROM sensors" \
  im_day "SELECT arg_min(day, flags) FROM sensors" \
  im_ts "SELECT arg_min(ts, flags) FROM sensors" \
  im_ch "SELECT arg_min(ch, flags) FROM sensors" \
  im_ch_id "SELECT arg_min(ch, id) FROM sensors" \
  im_loc "SELECT arg_min(location, flags) FROM sensors" \
  im_loc_id "SELECT arg_min(location, id) FROM sensors" \
  im_loc_ts "SELECT arg_min(location, ts) FROM sensors" \
  im_readmax "SELECT arg_min(reading, reading) FROM sensors" \
  im_grp "SELECT arg_min(reading, flags) FROM sensors GROUP BY location ORDER BY location" \
  im_lim0 "SELECT arg_min(reading, flags) FROM sensors LIMIT 0" \
  im_case "SELECT ARG_MIN(reading, flags) FROM sensors" \
  im_score1 "SELECT arg_min(score, id) FROM sensors WHERE id = 1" \
  im_day_id "SELECT arg_min(day, id) FROM sensors" \
  ud_note "SELECT string_distinct_agg(note, ',') FROM sensors" \
  ud_tag "SELECT string_distinct_agg(tag, ',') FROM sensors" \
  ud_location "SELECT string_distinct_agg(location, ',') FROM sensors" \
  ud_ch "SELECT string_distinct_agg(ch, ',') FROM sensors" \
  ud_one "SELECT string_distinct_agg(note, ',') FROM sensors WHERE id = 1" \
  ud_none "SELECT string_distinct_agg(note, ',') FROM sensors WHERE id > 100" \
  ud_neg "SELECT string_distinct_agg(note, ',') FROM sensors WHERE id = -1" \
  ud_empty "SELECT string_distinct_agg(note, ',') FROM sensors WHERE note = ''" \
  ud_case "SELECT STRING_DISTINCT_AGG(note, ',') FROM sensors" \
  ud_lim0 "SELECT string_distinct_agg(note, ',') FROM sensors LIMIT 0" \
  ud_grp "SELECT string_distinct_agg(note, ',') FROM sensors GROUP BY location ORDER BY location" \
  ud_by_note "SELECT string_distinct_agg(location, ',') FROM sensors GROUP BY note ORDER BY note" \
  ud_pipe "SELECT string_distinct_agg(note, '|') FROM sensors" \
  ud_beta "SELECT string_distinct_agg(note, 'β') FROM sensors" \
  ud_nul "SELECT string_distinct_agg(note, '') FROM sensors" \
  ud_nullsep "SELECT string_distinct_agg(note, null) FROM sensors" \
  ud_madrid "SELECT string_distinct_agg(location, ',') FROM sensors WHERE location = 'madrid'" \
  kp_flags "SELECT kurtosis_pop(flags) FROM sensors" \
  kp_one "SELECT kurtosis_pop(flags) FROM sensors WHERE id = 1" \
  kp_none "SELECT kurtosis_pop(flags) FROM sensors WHERE id > 100" \
  kp_read "SELECT kurtosis_pop(reading) FROM sensors" \
  kp_score "SELECT kurtosis_pop(score) FROM sensors" \
  kp_byte "SELECT kurtosis_pop(b) FROM sensors" \
  kp_code "SELECT kurtosis_pop(code) FROM sensors" \
  kp_id "SELECT kurtosis_pop(id) FROM sensors" \
  kp_idpos "SELECT kurtosis_pop(id) FROM sensors WHERE id > 0" \
  kp_flagpos "SELECT kurtosis_pop(flags) FROM sensors WHERE flags > 0" \
  kp_grp "SELECT kurtosis_pop(flags) FROM sensors GROUP BY location ORDER BY location" \
  kp_read_grp "SELECT kurtosis_pop(reading) FROM sensors GROUP BY location ORDER BY location" \
  kp_lim0 "SELECT kurtosis_pop(flags) FROM sensors LIMIT 0" \
  kp_case "SELECT KURTOSIS_POP(flags) FROM sensors" \
  kp_day "SELECT kurtosis_pop(day) FROM sensors" \
  kp_ts "SELECT kurtosis_pop(ts) FROM sensors" \
  wp_flags "SELECT skewness_pop(flags) FROM sensors" \
  wp_one "SELECT skewness_pop(flags) FROM sensors WHERE id = 1" \
  wp_none "SELECT skewness_pop(flags) FROM sensors WHERE id > 100" \
  wp_read "SELECT skewness_pop(reading) FROM sensors" \
  wp_score "SELECT skewness_pop(score) FROM sensors" \
  wp_byte "SELECT skewness_pop(b) FROM sensors" \
  wp_code "SELECT skewness_pop(code) FROM sensors" \
  wp_id "SELECT skewness_pop(id) FROM sensors" \
  wp_idpos "SELECT skewness_pop(id) FROM sensors WHERE id > 0" \
  wp_flagpos "SELECT skewness_pop(flags) FROM sensors WHERE flags > 0" \
  wp_grp "SELECT skewness_pop(flags) FROM sensors GROUP BY location ORDER BY location" \
  wp_read_grp "SELECT skewness_pop(reading) FROM sensors GROUP BY location ORDER BY location" \
  wp_lim0 "SELECT skewness_pop(flags) FROM sensors LIMIT 0" \
  wp_case "SELECT SKEWNESS_POP(flags) FROM sensors" \
  wp_day "SELECT skewness_pop(day) FROM sensors" \
  wp_ts "SELECT skewness_pop(ts) FROM sensors" \
  vw_read "SELECT vwap(reading, flags) FROM sensors" \
  vw_one "SELECT vwap(reading, flags) FROM sensors WHERE id = 1" \
  vw_none "SELECT vwap(reading, flags) FROM sensors WHERE id > 100" \
  vw_pos "SELECT vwap(reading, flags) FROM sensors WHERE flags > 0" \
  vw_score "SELECT vwap(score, flags) FROM sensors" \
  vw_id "SELECT vwap(id, flags) FROM sensors" \
  vw_byte "SELECT vwap(b, flags) FROM sensors" \
  vw_code "SELECT vwap(code, flags) FROM sensors" \
  vw_read_id "SELECT vwap(reading, id) FROM sensors" \
  vw_flags "SELECT vwap(flags, reading) FROM sensors" \
  vw_grp "SELECT vwap(reading, flags) FROM sensors GROUP BY location ORDER BY location" \
  vw_lim0 "SELECT vwap(reading, flags) FROM sensors LIMIT 0" \
  vw_case "SELECT VWAP(reading, flags) FROM sensors" \
  vw_neg "SELECT vwap(reading, flags) FROM sensors WHERE id = -1" \
  tw_read "SELECT twap(reading, ts) FROM sensors" \
  tw_one "SELECT twap(reading, ts) FROM sensors WHERE id = 1" \
  tw_none "SELECT twap(reading, ts) FROM sensors WHERE id > 100" \
  tw_neg "SELECT twap(reading, ts) FROM sensors WHERE id = -1" \
  tw_score "SELECT twap(score, ts) FROM sensors" \
  tw_id "SELECT twap(id, ts) FROM sensors" \
  tw_byte "SELECT twap(b, ts) FROM sensors" \
  tw_flags "SELECT twap(flags, ts) FROM sensors" \
  tw_grp "SELECT twap(reading, ts) FROM sensors GROUP BY location ORDER BY location" \
  tw_lim0 "SELECT twap(reading, ts) FROM sensors LIMIT 0" \
  tw_case "SELECT TWAP(reading, ts) FROM sensors" \
  sl_flags "SELECT sparkline(flags) FROM sensors" \
  sl_one "SELECT sparkline(flags) FROM sensors WHERE id = 1" \
  sl_none "SELECT sparkline(flags) FROM sensors WHERE id > 100" \
  sl_read "SELECT sparkline(reading) FROM sensors" \
  sl_score "SELECT sparkline(score) FROM sensors" \
  sl_byte "SELECT sparkline(b) FROM sensors" \
  sl_id "SELECT sparkline(id) FROM sensors" \
  sl_code "SELECT sparkline(code) FROM sensors" \
  sl_day "SELECT sparkline(day) FROM sensors" \
  sl_ts "SELECT sparkline(ts) FROM sensors" \
  sl_grp "SELECT sparkline(flags) FROM sensors GROUP BY location ORDER BY location" \
  sl_lim0 "SELECT sparkline(flags) FROM sensors LIMIT 0" \
  sl_case "SELECT SPARKLINE(flags) FROM sensors" \
  sl_width "SELECT sparkline(flags, 0, 42, 2) FROM sensors" \
  sl_wide "SELECT sparkline(flags, 0, 100, 2) FROM sensors" \
  sl_read_w "SELECT sparkline(reading, 0, 1.5, 2) FROM sensors" \
  sl_full "SELECT sparkline(flags, 0, 42, 10) FROM sensors" \
  sl_auto "SELECT sparkline(flags, null, null, 3) FROM sensors" \
  sl_neg "SELECT sparkline(flags) FROM sensors WHERE id = -1" \
  wa_read "SELECT weighted_avg(reading, flags) FROM sensors" \
  wa_one "SELECT weighted_avg(reading, flags) FROM sensors WHERE id = 1" \
  wa_none "SELECT weighted_avg(reading, flags) FROM sensors WHERE id > 100" \
  wa_neg "SELECT weighted_avg(reading, flags) FROM sensors WHERE id = -1" \
  wa_score "SELECT weighted_avg(score, flags) FROM sensors" \
  wa_id "SELECT weighted_avg(id, flags) FROM sensors" \
  wa_byte "SELECT weighted_avg(b, flags) FROM sensors" \
  wa_code "SELECT weighted_avg(code, flags) FROM sensors" \
  wa_flags "SELECT weighted_avg(flags, reading) FROM sensors" \
  wa_read_b "SELECT weighted_avg(reading, b) FROM sensors" \
  wa_flags_b "SELECT weighted_avg(flags, b) FROM sensors" \
  wa_score_b "SELECT weighted_avg(score, b) FROM sensors" \
  wa_cancel "SELECT weighted_avg(reading, id) FROM sensors" \
  wa_grp "SELECT weighted_avg(reading, flags) FROM sensors GROUP BY location ORDER BY location" \
  wa_lim0 "SELECT weighted_avg(reading, flags) FROM sensors LIMIT 0" \
  wa_case "SELECT WEIGHTED_AVG(reading, flags) FROM sensors" \
  wa_pos "SELECT weighted_avg(reading, flags) FROM sensors WHERE flags > 0" \
  wa_zero "SELECT weighted_avg(reading, flags) FROM sensors WHERE flags = 0" \
  wd_read "SELECT weighted_stddev(reading, flags) FROM sensors" \
  wd_one "SELECT weighted_stddev(reading, flags) FROM sensors WHERE id = 1" \
  wd_none "SELECT weighted_stddev(reading, flags) FROM sensors WHERE id > 100" \
  wd_neg "SELECT weighted_stddev(reading, flags) FROM sensors WHERE id = -1" \
  wd_score "SELECT weighted_stddev(score, flags) FROM sensors" \
  wd_id "SELECT weighted_stddev(id, flags) FROM sensors" \
  wd_byte "SELECT weighted_stddev(b, flags) FROM sensors" \
  wd_code "SELECT weighted_stddev(code, flags) FROM sensors" \
  wd_flags "SELECT weighted_stddev(flags, reading) FROM sensors" \
  wd_neg_w "SELECT weighted_stddev(reading, b) FROM sensors" \
  wd_self "SELECT weighted_stddev(flags, flags) FROM sensors" \
  wd_ts "SELECT weighted_stddev(ts, flags) FROM sensors" \
  wd_grp "SELECT weighted_stddev(reading, flags) FROM sensors GROUP BY location ORDER BY location" \
  wd_lim0 "SELECT weighted_stddev(reading, flags) FROM sensors LIMIT 0" \
  wd_case "SELECT WEIGHTED_STDDEV(reading, flags) FROM sensors" \
  wd_pos "SELECT weighted_stddev(reading, flags) FROM sensors WHERE flags > 0" \
  wf_read "SELECT weighted_stddev_freq(reading, flags) FROM sensors" \
  wf_one "SELECT weighted_stddev_freq(reading, flags) FROM sensors WHERE id = 1" \
  wf_none "SELECT weighted_stddev_freq(reading, flags) FROM sensors WHERE id > 100" \
  wf_neg "SELECT weighted_stddev_freq(reading, flags) FROM sensors WHERE id = -1" \
  wf_score "SELECT weighted_stddev_freq(score, flags) FROM sensors" \
  wf_id "SELECT weighted_stddev_freq(id, flags) FROM sensors" \
  wf_byte "SELECT weighted_stddev_freq(b, flags) FROM sensors" \
  wf_code "SELECT weighted_stddev_freq(code, flags) FROM sensors" \
  wf_flags "SELECT weighted_stddev_freq(flags, reading) FROM sensors" \
  wf_neg_w "SELECT weighted_stddev_freq(reading, b) FROM sensors" \
  wf_self "SELECT weighted_stddev_freq(flags, flags) FROM sensors" \
  wf_ts "SELECT weighted_stddev_freq(ts, flags) FROM sensors" \
  wf_grp "SELECT weighted_stddev_freq(reading, flags) FROM sensors GROUP BY location ORDER BY location" \
  wf_lim0 "SELECT weighted_stddev_freq(reading, flags) FROM sensors LIMIT 0" \
  wf_case "SELECT WEIGHTED_STDDEV_FREQ(reading, flags) FROM sensors" \
  wf_pos "SELECT weighted_stddev_freq(reading, flags) FROM sensors WHERE flags > 0" \
  wr_read "SELECT weighted_stddev_rel(reading, flags) FROM sensors" \
  wr_one "SELECT weighted_stddev_rel(reading, flags) FROM sensors WHERE id = 1" \
  wr_none "SELECT weighted_stddev_rel(reading, flags) FROM sensors WHERE id > 100" \
  wr_neg "SELECT weighted_stddev_rel(reading, flags) FROM sensors WHERE id = -1" \
  wr_score "SELECT weighted_stddev_rel(score, flags) FROM sensors" \
  wr_id "SELECT weighted_stddev_rel(id, flags) FROM sensors" \
  wr_byte "SELECT weighted_stddev_rel(b, flags) FROM sensors" \
  wr_code "SELECT weighted_stddev_rel(code, flags) FROM sensors" \
  wr_flags "SELECT weighted_stddev_rel(flags, reading) FROM sensors" \
  wr_neg_w "SELECT weighted_stddev_rel(reading, b) FROM sensors" \
  wr_self "SELECT weighted_stddev_rel(flags, flags) FROM sensors" \
  wr_ts "SELECT weighted_stddev_rel(ts, flags) FROM sensors" \
  wr_grp "SELECT weighted_stddev_rel(reading, flags) FROM sensors GROUP BY location ORDER BY location" \
  wr_lim0 "SELECT weighted_stddev_rel(reading, flags) FROM sensors LIMIT 0" \
  wr_case "SELECT WEIGHTED_STDDEV_REL(reading, flags) FROM sensors" \
  wr_pos "SELECT weighted_stddev_rel(reading, flags) FROM sensors WHERE flags > 0" \
  io_ts "SELECT isOrdered(ts) FROM sensors" \
  io_id "SELECT isOrdered(id) FROM sensors" \
  io_flags "SELECT isOrdered(flags) FROM sensors" \
  io_day "SELECT isOrdered(day) FROM sensors" \
  io_byte "SELECT isOrdered(b) FROM sensors" \
  io_code "SELECT isOrdered(code) FROM sensors" \
  io_one "SELECT isOrdered(id) FROM sensors WHERE id = 1" \
  io_none "SELECT isOrdered(id) FROM sensors WHERE id > 100" \
  io_null "SELECT isOrdered(note) FROM sensors WHERE id = 2" \
  io_flag1 "SELECT isOrdered(flags) FROM sensors WHERE id = 1" \
  io_madrid "SELECT isOrdered(id) FROM sensors WHERE location = 'madrid'" \
  io_day_mad "SELECT isOrdered(day) FROM sensors WHERE location = 'madrid'" \
  io_digit "SELECT isOrdered(ch) FROM sensors WHERE ch = '1'" \
  io_grp "SELECT isOrdered(id) FROM sensors GROUP BY location ORDER BY location" \
  io_grp_ts "SELECT isOrdered(ts) FROM sensors GROUP BY location ORDER BY location" \
  io_lim0 "SELECT isOrdered(id) FROM sensors LIMIT 0" \
  io_case "SELECT ISORDERED(ts) FROM sensors" \
  pd_flags "SELECT percentile_disc(flags, 0.5) FROM sensors" \
  pd_one "SELECT percentile_disc(flags, 0.5) FROM sensors WHERE id = 1" \
  pd_none "SELECT percentile_disc(flags, 0.5) FROM sensors WHERE id > 100" \
  pd_zero "SELECT percentile_disc(flags, 0) FROM sensors" \
  pd_high "SELECT percentile_disc(flags, 1) FROM sensors" \
  pd_neg "SELECT percentile_disc(flags, 0.5) FROM sensors WHERE id = -1" \
  pd_read "SELECT percentile_disc(reading, 0.5) FROM sensors" \
  pd_read0 "SELECT percentile_disc(reading, 0) FROM sensors" \
  pd_read1 "SELECT percentile_disc(reading, 1) FROM sensors" \
  pd_score "SELECT percentile_disc(score, 0.5) FROM sensors" \
  pd_id "SELECT percentile_disc(id, 0.5) FROM sensors" \
  pd_byte "SELECT percentile_disc(b, 0.5) FROM sensors" \
  pd_code "SELECT percentile_disc(code, 0.5) FROM sensors" \
  pd_day "SELECT percentile_disc(day, 0.5) FROM sensors" \
  pd_ts "SELECT percentile_disc(ts, 0.5) FROM sensors" \
  pd_grp "SELECT percentile_disc(flags, 0.5) FROM sensors GROUP BY location ORDER BY location" \
  pd_grp_r "SELECT percentile_disc(reading, 0.5) FROM sensors GROUP BY location ORDER BY location" \
  pd_lim0 "SELECT percentile_disc(flags, 0.5) FROM sensors LIMIT 0" \
  pd_case "SELECT PERCENTILE_DISC(flags, 0.5) FROM sensors" \
  pn_flags "SELECT percentile_cont(flags, 0.5) FROM sensors" \
  pn_quart "SELECT percentile_cont(flags, 0.25) FROM sensors" \
  pn_zero "SELECT percentile_cont(flags, 0) FROM sensors" \
  pn_high "SELECT percentile_cont(flags, 1) FROM sensors" \
  pn_one "SELECT percentile_cont(flags, 0.5) FROM sensors WHERE id = 1" \
  pn_none "SELECT percentile_cont(flags, 0.5) FROM sensors WHERE id > 100" \
  pn_read "SELECT percentile_cont(reading, 0.5) FROM sensors" \
  pn_read0 "SELECT percentile_cont(reading, 0) FROM sensors" \
  pn_read1 "SELECT percentile_cont(reading, 1) FROM sensors" \
  pn_score "SELECT percentile_cont(score, 0.5) FROM sensors" \
  pn_id "SELECT percentile_cont(id, 0.5) FROM sensors" \
  pn_byte "SELECT percentile_cont(b, 0.5) FROM sensors" \
  pn_code "SELECT percentile_cont(code, 0.5) FROM sensors" \
  pn_grp "SELECT percentile_cont(flags, 0.5) FROM sensors GROUP BY location ORDER BY location" \
  pn_grp_r "SELECT percentile_cont(reading, 0.5) FROM sensors GROUP BY location ORDER BY location" \
  pn_lim0 "SELECT percentile_cont(flags, 0.5) FROM sensors LIMIT 0" \
  pn_case "SELECT PERCENTILE_CONT(flags, 0.5) FROM sensors" \
  sy_flags "SELECT skewness_samp(flags) FROM sensors" \
  sy_one "SELECT skewness_samp(flags) FROM sensors WHERE id = 1" \
  sy_none "SELECT skewness_samp(flags) FROM sensors WHERE id > 100" \
  sy_read "SELECT skewness_samp(reading) FROM sensors" \
  sy_score "SELECT skewness_samp(score) FROM sensors" \
  sy_byte "SELECT skewness_samp(b) FROM sensors" \
  sy_code "SELECT skewness_samp(code) FROM sensors" \
  sy_id "SELECT skewness_samp(id) FROM sensors" \
  sy_idpos "SELECT skewness_samp(id) FROM sensors WHERE id > 0" \
  sy_flagpos "SELECT skewness_samp(flags) FROM sensors WHERE flags > 0" \
  sy_grp "SELECT skewness_samp(flags) FROM sensors GROUP BY location ORDER BY location" \
  sy_read_grp "SELECT skewness_samp(reading) FROM sensors GROUP BY location ORDER BY location" \
  sy_lim0 "SELECT skewness_samp(flags) FROM sensors LIMIT 0" \
  sy_day "SELECT skewness_samp(day) FROM sensors" \
  sy_ts "SELECT skewness_samp(ts) FROM sensors" \
  sy_case "SELECT SKEWNESS_SAMP(flags) FROM sensors" \
  qc_flags "SELECT quantile_cont(flags, 0.5) FROM sensors" \
  qc_quart "SELECT quantile_cont(flags, 0.25) FROM sensors" \
  qc_zero "SELECT quantile_cont(flags, 0) FROM sensors" \
  qc_high "SELECT quantile_cont(flags, 1) FROM sensors" \
  qc_one "SELECT quantile_cont(flags, 0.5) FROM sensors WHERE id = 1" \
  qc_none "SELECT quantile_cont(flags, 0.5) FROM sensors WHERE id > 100" \
  qc_read "SELECT quantile_cont(reading, 0.5) FROM sensors" \
  qc_read0 "SELECT quantile_cont(reading, 0) FROM sensors" \
  qc_read1 "SELECT quantile_cont(reading, 1) FROM sensors" \
  qc_score "SELECT quantile_cont(score, 0.5) FROM sensors" \
  qc_id "SELECT quantile_cont(id, 0.5) FROM sensors" \
  qc_byte "SELECT quantile_cont(b, 0.5) FROM sensors" \
  qc_code "SELECT quantile_cont(code, 0.5) FROM sensors" \
  qc_grp "SELECT quantile_cont(flags, 0.5) FROM sensors GROUP BY location ORDER BY location" \
  qc_grp_r "SELECT quantile_cont(reading, 0.5) FROM sensors GROUP BY location ORDER BY location" \
  qc_lim0 "SELECT quantile_cont(flags, 0.5) FROM sensors LIMIT 0" \
  qc_case "SELECT QUANTILE_CONT(flags, 0.5) FROM sensors" \
  qd_flags "SELECT quantile_disc(flags, 0.5) FROM sensors" \
  qd_one "SELECT quantile_disc(flags, 0.5) FROM sensors WHERE id = 1" \
  qd_none "SELECT quantile_disc(flags, 0.5) FROM sensors WHERE id > 100" \
  qd_zero "SELECT quantile_disc(flags, 0) FROM sensors" \
  qd_high "SELECT quantile_disc(flags, 1) FROM sensors" \
  qd_neg "SELECT quantile_disc(flags, 0.5) FROM sensors WHERE id = -1" \
  qd_read "SELECT quantile_disc(reading, 0.5) FROM sensors" \
  qd_read0 "SELECT quantile_disc(reading, 0) FROM sensors" \
  qd_read1 "SELECT quantile_disc(reading, 1) FROM sensors" \
  qd_score "SELECT quantile_disc(score, 0.5) FROM sensors" \
  qd_id "SELECT quantile_disc(id, 0.5) FROM sensors" \
  qd_byte "SELECT quantile_disc(b, 0.5) FROM sensors" \
  qd_code "SELECT quantile_disc(code, 0.5) FROM sensors" \
  qd_day "SELECT quantile_disc(day, 0.5) FROM sensors" \
  qd_ts "SELECT quantile_disc(ts, 0.5) FROM sensors" \
  qd_grp "SELECT quantile_disc(flags, 0.5) FROM sensors GROUP BY location ORDER BY location" \
  qd_grp_r "SELECT quantile_disc(reading, 0.5) FROM sensors GROUP BY location ORDER BY location" \
  qd_lim0 "SELECT quantile_disc(flags, 0.5) FROM sensors LIMIT 0" \
  qd_case "SELECT QUANTILE_DISC(flags, 0.5) FROM sensors" \
  gl_qualified_note "SELECT glob(s.note, 'a*') FROM sensors AS s" \
  gl_all "SELECT glob(note, 'a*') FROM sensors" \
  gl_one "SELECT glob(note, 'a*') FROM sensors WHERE id = 1" \
  gl_null "SELECT glob(note, 'a*') FROM sensors WHERE id = 2" \
  gl_z "SELECT glob(note, 'z*') FROM sensors WHERE id = 1" \
  gl_empty "SELECT glob(note, '*') FROM sensors WHERE note = ''" \
  gl_q "SELECT glob(note, '?lpha') FROM sensors WHERE id = 1" \
  gl_beta "SELECT glob(note, 'β*') FROM sensors WHERE id = -1" \
  gl_class "SELECT glob(note, '[a-z]*') FROM sensors WHERE id = 1" \
  gl_tag "SELECT glob(tag, 'v*') FROM sensors WHERE id = 1" \
  gl_sym "SELECT glob(location, 'ma*') FROM sensors WHERE id = 1" \
  gl_char "SELECT glob(ch, 'A') FROM sensors WHERE id = 1" \
  gl_lit "SELECT glob('alpha', 'a*') FROM sensors LIMIT 1" \
  gl_case "SELECT GLOB(note, 'a*') FROM sensors WHERE id = 1" \
  gl_none "SELECT glob(note, 'a*') FROM sensors WHERE id > 100" \
  gl_lim0 "SELECT glob(note, 'a*') FROM sensors LIMIT 0" \
  ik_qualified_note "SELECT ilike(s.note, 'A%') FROM sensors AS s" \
  ik_all "SELECT ilike(note, 'A%') FROM sensors" \
  ik_one "SELECT ilike(note, 'A%') FROM sensors WHERE id = 1" \
  ik_null "SELECT ilike(note, 'A%') FROM sensors WHERE id = 2" \
  ik_z "SELECT ilike(note, 'Z%') FROM sensors WHERE id = 1" \
  ik_blank "SELECT ilike(note, '') FROM sensors WHERE id = 1" \
  ik_nullpat "SELECT ilike(note, null) FROM sensors WHERE id = 1" \
  ik_pct "SELECT ilike(note, '%') FROM sensors WHERE note = ''" \
  ik_under "SELECT ilike(note, '_') FROM sensors WHERE id = 1" \
  ik_mid "SELECT ilike(note, 'A_PHA') FROM sensors WHERE id = 1" \
  ik_tag "SELECT ilike(tag, 'v%') FROM sensors WHERE id = 1" \
  ik_sym "SELECT ilike(location, 'M%') FROM sensors WHERE id = 1" \
  ik_char "SELECT ilike(ch, 'a') FROM sensors WHERE id = 1" \
  ik_lit "SELECT ilike('Alpha', 'a%') FROM sensors LIMIT 1" \
  ik_beta "SELECT ilike(note, 'Β%') FROM sensors WHERE id = -1" \
  ik_esc "SELECT ilike(note, 'a\\%') FROM sensors WHERE id = 1" \
  ik_case "SELECT ILIKE(note, 'A%') FROM sensors WHERE id = 1" \
  ik_none "SELECT ilike(note, 'A%') FROM sensors WHERE id > 100" \
  ik_lim0 "SELECT ilike(note, 'A%') FROM sensors LIMIT 0" \
  lk_qualified_note "SELECT like(s.note, 'a%') FROM sensors AS s" \
  lk_all "SELECT like(note, 'a%') FROM sensors" \
  lk_one "SELECT like(note, 'a%') FROM sensors WHERE id = 1" \
  lk_upper "SELECT like(note, 'A%') FROM sensors WHERE id = 1" \
  lk_null "SELECT like(note, 'a%') FROM sensors WHERE id = 2" \
  lk_blank "SELECT like(note, '') FROM sensors WHERE id = 1" \
  lk_nullpat "SELECT like(note, null) FROM sensors WHERE id = 1" \
  lk_pct "SELECT like(note, '%') FROM sensors WHERE note = ''" \
  lk_under "SELECT like(note, '_') FROM sensors WHERE id = 1" \
  lk_mid "SELECT like(note, 'a_pha') FROM sensors WHERE id = 1" \
  lk_tag "SELECT like(tag, 'v%') FROM sensors WHERE id = 1" \
  lk_sym "SELECT like(location, 'ma%') FROM sensors WHERE id = 1" \
  lk_char "SELECT like(ch, 'A') FROM sensors WHERE id = 1" \
  lk_lit "SELECT like('Alpha', 'a%') FROM sensors LIMIT 1" \
  lk_beta "SELECT like(note, 'β%') FROM sensors WHERE id = -1" \
  lk_esc "SELECT like(note, 'a\\%') FROM sensors WHERE id = 1" \
  lk_case "SELECT LIKE(note, 'a%') FROM sensors WHERE id = 1" \
  lk_none "SELECT like(note, 'a%') FROM sensors WHERE id > 100" \
  lk_lim0 "SELECT like(note, 'a%') FROM sensors LIMIT 0" \
  sx_qualified_id "SELECT switch(s.id, 1, 'one', 'other') FROM sensors AS s" \
  sx_all "SELECT switch(id, 1, 'one', 'other') FROM sensors" \
  sx_one "SELECT switch(id, 1, 'one', 'other') FROM sensors WHERE id = 1" \
  sx_noelse "SELECT switch(id, 1, 'one') FROM sensors" \
  sx_two "SELECT switch(id, 1, 'one', 2, 'two', 'other') FROM sensors" \
  sx_note "SELECT switch(note, 'alpha', 7, 0) FROM sensors" \
  sx_sym "SELECT switch(location, 'madrid', 'es', 'other') FROM sensors" \
  sx_case "SELECT SWITCH(id, 1, 'one', 'other') FROM sensors WHERE id = 1" \
  sx_none "SELECT switch(id, 1, 'one', 'other') FROM sensors WHERE id > 100" \
  sx_lim0 "SELECT switch(id, 1, 'one', 'other') FROM sensors LIMIT 0" \
  bn_qualified_flags "SELECT bar(s.flags, 0, 42, 4) FROM sensors AS s" \
  bn_all "SELECT bar(flags, 0, 42, 4) FROM sensors" \
  bn_read "SELECT bar(reading, 0, 2, 4) FROM sensors WHERE id = 1" \
  bn_reads "SELECT bar(reading, 0, 2, 4) FROM sensors" \
  bn_null "SELECT bar(flags, 0, 42, 4) FROM sensors WHERE id = 2" \
  bn_flat "SELECT bar(flags, 5, 5, 4) FROM sensors WHERE id = 1" \
  bn_zero "SELECT bar(flags, 0, 42, 0) FROM sensors WHERE id = 1" \
  bn_case "SELECT BAR(flags, 0, 42, 4) FROM sensors WHERE id = 1" \
  bn_none "SELECT bar(flags, 0, 42, 4) FROM sensors WHERE id > 100" \
  bn_lim0 "SELECT bar(flags, 0, 42, 4) FROM sensors LIMIT 0" \
  hv_all "SELECT haversine_dist_deg(reading, score, ts) FROM sensors" \
  hv_one "SELECT haversine_dist_deg(reading, score, ts) FROM sensors WHERE id = 1" \
  hv_none "SELECT haversine_dist_deg(reading, score, ts) FROM sensors WHERE id > 100" \
  hv_case "SELECT HAVERSINE_DIST_DEG(reading, score, ts) FROM sensors WHERE id = 1" \
  hv_lim0 "SELECT haversine_dist_deg(reading, score, ts) FROM sensors LIMIT 0" \
  tq_all "SELECT timestamp_sequence(0, 1000000) FROM sensors" \
  tq_one "SELECT timestamp_sequence(0, 1000000) FROM sensors WHERE id = 1" \
  tq_none "SELECT timestamp_sequence(0, 1000000) FROM sensors WHERE id > 100" \
  tq_back "SELECT timestamp_sequence(1000000, -1000000) FROM sensors" \
  tq_qualified_ts "SELECT timestamp_sequence(s.ts, 1) FROM sensors AS s" \
  tq_ts "SELECT timestamp_sequence(ts, 1000) FROM sensors" \
  tq_nullstep "SELECT timestamp_sequence(0, null) FROM sensors" \
  tq_null "SELECT timestamp_sequence(null, 1000) FROM sensors WHERE id = 1" \
  tq_case "SELECT TIMESTAMP_SEQUENCE(0, 1000) FROM sensors WHERE id = 1" \
  tq_last "SELECT timestamp_sequence(0, 1000000) FROM sensors LIMIT -1" \
  tq_order "SELECT timestamp_sequence(0, 1000000) FROM sensors ORDER BY id" \
  tq_lim0 "SELECT timestamp_sequence(0, 1000000) FROM sensors LIMIT 0" \
  mp_all "SELECT mid(reading, score) FROM sensors" \
  mi_alias_reading_score "SELECT mid(s.reading, s.score) FROM sensors AS s ORDER BY s.ts" \
  mp_one "SELECT mid(reading, score) FROM sensors WHERE id = 1" \
  mp_null "SELECT mid(reading, score) FROM sensors WHERE id = 2" \
  mp_none "SELECT mid(reading, score) FROM sensors WHERE id > 100" \
  mp_int "SELECT mid(flags, id) FROM sensors WHERE id = 1" \
  mp_case "SELECT MID(reading, score) FROM sensors WHERE id = 1" \
  mp_lim0 "SELECT mid(reading, score) FROM sensors LIMIT 0" \
  sb_all "SELECT spread(reading, score) FROM sensors" \
  sd_alias_reading_score "SELECT spread(s.reading, s.score) FROM sensors AS s ORDER BY s.ts" \
  sb_one "SELECT spread(reading, score) FROM sensors WHERE id = 1" \
  sb_null "SELECT spread(reading, score) FROM sensors WHERE id = 2" \
  sb_none "SELECT spread(reading, score) FROM sensors WHERE id > 100" \
  sb_int "SELECT spread(flags, id) FROM sensors WHERE id = 1" \
  sb_case "SELECT SPREAD(reading, score) FROM sensors WHERE id = 1" \
  sb_lim0 "SELECT spread(reading, score) FROM sensors LIMIT 0" \
  bp_all "SELECT spread_bps(reading, score) FROM sensors" \
  bp_alias_reading_score "SELECT spread_bps(s.reading, s.score) FROM sensors AS s ORDER BY s.ts" \
  bp_one "SELECT spread_bps(reading, score) FROM sensors WHERE id = 1" \
  bp_null "SELECT spread_bps(reading, score) FROM sensors WHERE id = 2" \
  bp_none "SELECT spread_bps(reading, score) FROM sensors WHERE id > 100" \
  bp_int "SELECT spread_bps(flags, id) FROM sensors WHERE id = 1" \
  bp_case "SELECT SPREAD_BPS(reading, score) FROM sensors WHERE id = 1" \
  bp_lim0 "SELECT spread_bps(reading, score) FROM sensors LIMIT 0" \
  wm_all "SELECT wmid(flags, reading, score, id) FROM sensors" \
  wm_one "SELECT wmid(flags, reading, score, id) FROM sensors WHERE id = 1" \
  wm_null "SELECT wmid(flags, reading, score, id) FROM sensors WHERE id = 2" \
  wm_none "SELECT wmid(flags, reading, score, id) FROM sensors WHERE id > 100" \
  wm_case "SELECT WMID(flags, reading, score, id) FROM sensors WHERE id = 1" \
  wm_lim0 "SELECT wmid(flags, reading, score, id) FROM sensors LIMIT 0" \
  wm_alias_args "SELECT wmid(s.id, s.reading, s.score, s.id) FROM sensors AS s ORDER BY s.ts" \
  bt_all "SELECT between(id, 1, 2) FROM sensors" \
  bt_alias_function "SELECT between(s.id, 1, 2) FROM sensors AS s" \
  bt_alias_order_with_source "SELECT s.id, s.id BETWEEN 1 AND 2 FROM sensors AS s ORDER BY s.ts" \
  bt_alias_order_operand "SELECT s.id BETWEEN 1 AND 2 FROM sensors AS s ORDER BY s.id" \
  wf_null_low_not "SELECT id FROM sensors WHERE id NOT BETWEEN NULL AND 2" \
  wf_null_low "SELECT id FROM sensors WHERE id BETWEEN NULL AND 2" \
  wf_reverse "SELECT id FROM sensors WHERE id BETWEEN 2 AND 1" \
  wf_alias_limit0 "SELECT s.id FROM sensors AS s WHERE s.id BETWEEN 1 AND 2 LIMIT 0" \
  wf_alias_not_between "SELECT s.id FROM sensors AS s WHERE s.id NOT BETWEEN 1 AND 2 ORDER BY s.ts" \
  wf_alias_between "SELECT s.id FROM sensors AS s WHERE s.id BETWEEN 1 AND 2 ORDER BY s.ts" \
  bt_alias_not_operator "SELECT s.id NOT BETWEEN 1 AND 2 FROM sensors AS s" \
  bt_alias_operator "SELECT s.id BETWEEN 1 AND 2 FROM sensors AS s" \
  bt_one "SELECT between(id, 1, 2) FROM sensors WHERE id = 1" \
  bt_two "SELECT between(id, 1, 2) FROM sensors WHERE id = 2" \
  bt_none "SELECT between(id, 1, 2) FROM sensors WHERE id > 100" \
  bt_rev "SELECT between(id, 2, 1) FROM sensors" \
  bt_ts "SELECT between(ts, ts, ts) FROM sensors" \
  bt_day "SELECT between(day, day, day) FROM sensors" \
  bt_null "SELECT between(id, null, 2) FROM sensors WHERE id = 1" \
  bt_lim0 "SELECT between(id, 1, 2) FROM sensors LIMIT 0" \
  iq_all "SELECT id in (1, -1) FROM sensors" \
  iq_qualified_id "SELECT s.id IN (1, 2) FROM sensors AS s ORDER BY s.ts" \
  iq_one "SELECT id in (1, -1) FROM sensors WHERE id = 1" \
  iq_two "SELECT id in (1, -1) FROM sensors WHERE id = 2" \
  iq_none "SELECT id in (1, -1) FROM sensors WHERE id > 100" \
  iq_note "SELECT note in ('alpha', '') FROM sensors" \
  iq_loc "SELECT location in ('madrid', '東京') FROM sensors" \
  iq_dbl "SELECT reading in (1.5, 0) FROM sensors" \
  iq_lim0 "SELECT id in (1, -1) FROM sensors LIMIT 0" \
  eq_all "SELECT id = 1 FROM sensors" \
  eq_qualified_id "SELECT s.id = 1 FROM sensors AS s ORDER BY s.ts" \
  eq_one "SELECT id = 1 FROM sensors WHERE id = 1" \
  eq_two "SELECT id = 1 FROM sensors WHERE id = 2" \
  eq_none "SELECT id = 1 FROM sensors WHERE id > 100" \
  eq_null "SELECT id = null FROM sensors" \
  eq_note "SELECT note = 'alpha' FROM sensors" \
  eq_empty "SELECT note = '' FROM sensors" \
  eq_zero "SELECT reading = 0 FROM sensors" \
  eq_lim0 "SELECT id = 1 FROM sensors LIMIT 0" \
  ne_all "SELECT id <> 1 FROM sensors" \
  ne_one "SELECT id <> 1 FROM sensors WHERE id = 1" \
  ne_two "SELECT id <> 1 FROM sensors WHERE id = 2" \
  ne_none "SELECT id <> 1 FROM sensors WHERE id > 100" \
  ne_null "SELECT id <> null FROM sensors" \
  ne_note "SELECT note <> 'alpha' FROM sensors" \
  ne_empty "SELECT note <> '' FROM sensors" \
  ne_zero "SELECT reading <> 0 FROM sensors" \
  ne_bang "SELECT id != 1 FROM sensors WHERE id = 1" \
  ne_lim0 "SELECT id <> 1 FROM sensors LIMIT 0" \
  lt_all "SELECT id < 1 FROM sensors" \
  lt_one "SELECT id < 1 FROM sensors WHERE id = 1" \
  lt_neg "SELECT id < 1 FROM sensors WHERE id = -1" \
  lt_none "SELECT id < 1 FROM sensors WHERE id > 100" \
  lt_null "SELECT id < null FROM sensors" \
  lt_zero "SELECT reading < 0 FROM sensors" \
  lt_note "SELECT note < 'alpha' FROM sensors" \
  lt_lim0 "SELECT id < 1 FROM sensors LIMIT 0" \
  gt_all "SELECT id > 1 FROM sensors" \
  gt_one "SELECT id > 1 FROM sensors WHERE id = 1" \
  gt_two "SELECT id > 1 FROM sensors WHERE id = 2" \
  gt_none "SELECT id > 1 FROM sensors WHERE id > 100" \
  gt_null "SELECT id > null FROM sensors" \
  gt_zero "SELECT reading > 0 FROM sensors" \
  gt_note "SELECT note > 'alpha' FROM sensors" \
  gt_lim0 "SELECT id > 1 FROM sensors LIMIT 0" \
  gq_all "SELECT id >= 1 FROM sensors" \
  gq_one "SELECT id >= 1 FROM sensors WHERE id = 1" \
  gq_neg "SELECT id >= 1 FROM sensors WHERE id = -1" \
  gq_none "SELECT id >= 1 FROM sensors WHERE id > 100" \
  gq_null "SELECT id >= null FROM sensors" \
  gq_zero "SELECT reading >= 0 FROM sensors" \
  gq_note "SELECT note >= 'alpha' FROM sensors" \
  gq_lim0 "SELECT id >= 1 FROM sensors LIMIT 0" \
  lq_all "SELECT id <= 1 FROM sensors" \
  lq_one "SELECT id <= 1 FROM sensors WHERE id = 1" \
  lq_two "SELECT id <= 1 FROM sensors WHERE id = 2" \
  lq_none "SELECT id <= 1 FROM sensors WHERE id > 100" \
  lq_null "SELECT id <= null FROM sensors" \
  lq_zero "SELECT reading <= 0 FROM sensors" \
  lq_note "SELECT note <= 'alpha' FROM sensors" \
  lq_lim0 "SELECT id <= 1 FROM sensors LIMIT 0" \
  ad_all "SELECT id + 1 FROM sensors" \
  ad_qualified_id "SELECT s.id + 1 FROM sensors AS s ORDER BY s.ts" \
  ad_one "SELECT id + 1 FROM sensors WHERE id = 1" \
  ad_two "SELECT id + 1 FROM sensors WHERE id = 2" \
  ad_none "SELECT id + 1 FROM sensors WHERE id > 100" \
  ad_null "SELECT id + null FROM sensors" \
  ad_zero "SELECT reading + 0 FROM sensors" \
  ad_flags "SELECT flags + 1 FROM sensors" \
  ad_lim0 "SELECT id + 1 FROM sensors LIMIT 0" \
  mn_all "SELECT id - 1 FROM sensors" \
  mn_one "SELECT id - 1 FROM sensors WHERE id = 1" \
  mn_two "SELECT id - 1 FROM sensors WHERE id = 2" \
  mn_none "SELECT id - 1 FROM sensors WHERE id > 100" \
  mn_null "SELECT id - null FROM sensors" \
  mn_zero "SELECT reading - 0 FROM sensors" \
  mn_flags "SELECT flags - 1 FROM sensors" \
  mn_lim0 "SELECT id - 1 FROM sensors LIMIT 0" \
  mu_all "SELECT id * 2 FROM sensors" \
  mu_one "SELECT id * 2 FROM sensors WHERE id = 1" \
  mu_two "SELECT id * 2 FROM sensors WHERE id = 2" \
  mu_none "SELECT id * 2 FROM sensors WHERE id > 100" \
  mu_null "SELECT id * null FROM sensors" \
  mu_zero "SELECT reading * 0 FROM sensors" \
  mu_flags "SELECT flags * 2 FROM sensors" \
  mu_lim0 "SELECT id * 2 FROM sensors LIMIT 0" \
  dv_all "SELECT id / 2 FROM sensors" \
  dv_one "SELECT id / 2 FROM sensors WHERE id = 1" \
  dv_two "SELECT id / 2 FROM sensors WHERE id = 2" \
  dv_none "SELECT id / 2 FROM sensors WHERE id > 100" \
  dv_null "SELECT id / null FROM sensors" \
  dv_zero "SELECT id / 0 FROM sensors" \
  dv_read "SELECT reading / 2 FROM sensors" \
  dv_flags "SELECT flags / 2 FROM sensors" \
  dv_lim0 "SELECT id / 2 FROM sensors LIMIT 0" \
  rm_all "SELECT id % 2 FROM sensors" \
  rm_one "SELECT id % 2 FROM sensors WHERE id = 1" \
  rm_two "SELECT id % 2 FROM sensors WHERE id = 2" \
  rm_none "SELECT id % 2 FROM sensors WHERE id > 100" \
  rm_null "SELECT id % null FROM sensors" \
  rm_zero "SELECT id % 0 FROM sensors" \
  rm_read "SELECT reading % 2 FROM sensors" \
  rm_flags "SELECT flags % 2 FROM sensors" \
  rm_lim0 "SELECT id % 2 FROM sensors LIMIT 0" \
  ng_all "SELECT -id FROM sensors" \
  ng_qualified_id "SELECT -s.id FROM sensors AS s ORDER BY s.ts" \
  ng_one "SELECT -id FROM sensors WHERE id = 1" \
  ng_neg "SELECT -id FROM sensors WHERE id = -1" \
  ng_none "SELECT -id FROM sensors WHERE id > 100" \
  ng_read "SELECT -reading FROM sensors" \
  ng_flags "SELECT -flags FROM sensors" \
  ng_score "SELECT -score FROM sensors" \
  ng_byte "SELECT -b FROM sensors" \
  ng_code "SELECT -code FROM sensors" \
  ng_lim0 "SELECT -id FROM sensors LIMIT 0" \
  bc_all "SELECT ~id FROM sensors" \
  bc_qualified_id "SELECT ~s.id FROM sensors AS s ORDER BY s.ts" \
  bc_one "SELECT ~id FROM sensors WHERE id = 1" \
  bc_neg "SELECT ~id FROM sensors WHERE id = -1" \
  bc_none "SELECT ~id FROM sensors WHERE id > 100" \
  bc_flags "SELECT ~flags FROM sensors" \
  bc_byte "SELECT ~b FROM sensors" \
  bc_code "SELECT ~code FROM sensors" \
  bc_day "SELECT ~day FROM sensors" \
  bc_ts "SELECT ~ts FROM sensors" \
  bc_loc "SELECT ~location FROM sensors" \
  bc_lim0 "SELECT ~id FROM sensors LIMIT 0" \
  nd_all "SELECT ok and ok FROM sensors" \
  nd_one "SELECT ok and ok FROM sensors WHERE id = 1" \
  nd_none "SELECT ok and ok FROM sensors WHERE id > 100" \
  nd_false "SELECT ok and false FROM sensors" \
  nd_qualified_flags "SELECT s.ok AND false FROM sensors AS s ORDER BY s.ts" \
  nd_null "SELECT ok and null FROM sensors" \
  nd_true "SELECT ok and true FROM sensors" \
  dj_all "SELECT ok or ok FROM sensors" \
  dj_one "SELECT ok or ok FROM sensors WHERE id = 1" \
  dj_two "SELECT ok or ok FROM sensors WHERE id = 2" \
  dj_none "SELECT ok or ok FROM sensors WHERE id > 100" \
  dj_false "SELECT ok or false FROM sensors" \
  dj_null "SELECT ok or null FROM sensors" \
  dj_true "SELECT ok or true FROM sensors" \
  cc_all "SELECT id + id FROM sensors" \
  cc_one "SELECT id + id FROM sensors WHERE id = 1" \
  cc_two "SELECT id + id FROM sensors WHERE id = 2" \
  cc_none "SELECT id + id FROM sensors WHERE id > 100" \
  cc_read "SELECT reading + reading FROM sensors" \
  cc_flags "SELECT flags + flags FROM sensors" \
  cc_mix "SELECT id + flags FROM sensors" \
  ms_all "SELECT id - id FROM sensors" \
  ms_one "SELECT id - id FROM sensors WHERE id = 1" \
  ms_neg "SELECT id - id FROM sensors WHERE id = -1" \
  ms_none "SELECT id - id FROM sensors WHERE id > 100" \
  ms_read "SELECT reading - reading FROM sensors" \
  ms_flags "SELECT flags - flags FROM sensors" \
  ms_mix "SELECT id - flags FROM sensors" \
  ms_rev "SELECT flags - id FROM sensors" \
  mx_all "SELECT id * id FROM sensors" \
  mx_one "SELECT id * id FROM sensors WHERE id = 1" \
  mx_neg "SELECT id * id FROM sensors WHERE id = -1" \
  mx_none "SELECT id * id FROM sensors WHERE id > 100" \
  mx_read "SELECT reading * reading FROM sensors" \
  mx_flags "SELECT flags * flags FROM sensors" \
  mx_mix "SELECT id * flags FROM sensors" \
  mx_rev "SELECT flags * id FROM sensors" \
  dx_all "SELECT id / id FROM sensors" \
  dx_one "SELECT id / id FROM sensors WHERE id = 1" \
  dx_neg "SELECT id / id FROM sensors WHERE id = -1" \
  dx_none "SELECT id / id FROM sensors WHERE id > 100" \
  dx_read "SELECT reading / reading FROM sensors" \
  dx_flags "SELECT flags / flags FROM sensors" \
  dx_mix "SELECT id / flags FROM sensors" \
  dx_rev "SELECT flags / id FROM sensors" \
  rx_all "SELECT id % id FROM sensors" \
  rx_one "SELECT id % id FROM sensors WHERE id = 1" \
  rx_neg "SELECT id % id FROM sensors WHERE id = -1" \
  rx_none "SELECT id % id FROM sensors WHERE id > 100" \
  rx_read "SELECT reading % reading FROM sensors" \
  rx_flags "SELECT flags % flags FROM sensors" \
  rx_mix "SELECT id % flags FROM sensors" \
  rx_rev "SELECT flags % id FROM sensors" \
  po_all "SELECT id || note FROM sensors" \
  po_one "SELECT id || note FROM sensors WHERE id = 1" \
  po_neg "SELECT id || note FROM sensors WHERE id = -1" \
  po_none "SELECT id || note FROM sensors WHERE id > 100" \
  po_note "SELECT note || note FROM sensors" \
  po_loc "SELECT note || location FROM sensors" \
  po_id "SELECT id || id FROM sensors" \
  nk_all "SELECT not ok FROM sensors" \
  nk_one "SELECT not ok FROM sensors WHERE id = 1" \
  nk_two "SELECT not ok FROM sensors WHERE id = 2" \
  nk_none "SELECT not ok FROM sensors WHERE id > 100" \
  nl_all "SELECT id IS NULL FROM sensors" \
  nl_one "SELECT id IS NULL FROM sensors WHERE id = 1" \
  nl_none "SELECT id IS NULL FROM sensors WHERE id > 100" \
  nl_note "SELECT note IS NULL FROM sensors" \
  nl_ok "SELECT ok IS NULL FROM sensors" \
  nl_read "SELECT reading IS NULL FROM sensors" \
  nn_all "SELECT id IS NOT NULL FROM sensors" \
  nn_one "SELECT id IS NOT NULL FROM sensors WHERE id = 1" \
  nn_none "SELECT id IS NOT NULL FROM sensors WHERE id > 100" \
  nn_note "SELECT note IS NOT NULL FROM sensors" \
  nn_ok "SELECT ok IS NOT NULL FROM sensors" \
  nn_read "SELECT reading IS NOT NULL FROM sensors" \
  bi_all "SELECT id BETWEEN 1 AND 2 FROM sensors" \
  bi_one "SELECT id BETWEEN 1 AND 2 FROM sensors WHERE id = 1" \
  bi_neg "SELECT id BETWEEN 1 AND 2 FROM sensors WHERE id = -1" \
  bi_none "SELECT id BETWEEN 1 AND 2 FROM sensors WHERE id > 100" \
  bi_flags "SELECT flags BETWEEN 0 AND 10 FROM sensors" \
  bi_same "SELECT id BETWEEN id AND id FROM sensors" \
  nb_all "SELECT id NOT BETWEEN 1 AND 2 FROM sensors" \
  nb_one "SELECT id NOT BETWEEN 1 AND 2 FROM sensors WHERE id = 1" \
  nb_neg "SELECT id NOT BETWEEN 1 AND 2 FROM sensors WHERE id = -1" \
  nb_none "SELECT id NOT BETWEEN 1 AND 2 FROM sensors WHERE id > 100" \
  nb_flags "SELECT flags NOT BETWEEN 0 AND 10 FROM sensors" \
  nb_same "SELECT id NOT BETWEEN id AND id FROM sensors" \
  lk_all "SELECT note LIKE 'a%' FROM sensors" \
  lk_one "SELECT note LIKE 'a%' FROM sensors WHERE id = 1" \
  lk_none "SELECT note LIKE 'a%' FROM sensors WHERE id > 100" \
  lk_eta "SELECT note LIKE '%eta' FROM sensors" \
  lk_loc "SELECT location LIKE 'mad%' FROM sensors" \
  nu_all "SELECT note NOT LIKE 'a%' FROM sensors" \
  nu_one "SELECT note NOT LIKE 'a%' FROM sensors WHERE id = 1" \
  nu_none "SELECT note NOT LIKE 'a%' FROM sensors WHERE id > 100" \
  nu_eta "SELECT note NOT LIKE '%eta' FROM sensors" \
  nu_loc "SELECT location NOT LIKE 'mad%' FROM sensors" \
  iu_all "SELECT note ILIKE 'A%' FROM sensors" \
  iu_one "SELECT note ILIKE 'A%' FROM sensors WHERE id = 1" \
  iu_none "SELECT note ILIKE 'A%' FROM sensors WHERE id > 100" \
  iu_eta "SELECT note ILIKE '%ETA' FROM sensors" \
  iu_loc "SELECT location ILIKE 'MAD%' FROM sensors" \
  ny_all "SELECT note NOT ILIKE 'A%' FROM sensors" \
  ny_one "SELECT note NOT ILIKE 'A%' FROM sensors WHERE id = 1" \
  ny_none "SELECT note NOT ILIKE 'A%' FROM sensors WHERE id > 100" \
  ny_eta "SELECT note NOT ILIKE '%ETA' FROM sensors" \
  ny_loc "SELECT location NOT ILIKE 'MAD%' FROM sensors" \
  td_all "SELECT note ~ 'a.*' FROM sensors" \
  td_one "SELECT note ~ 'a.*' FROM sensors WHERE id = 1" \
  td_none "SELECT note ~ 'a.*' FROM sensors WHERE id > 100" \
  td_eta "SELECT note ~ '.*eta' FROM sensors" \
  td_loc "SELECT location ~ 'mad.*' FROM sensors" \
  nx_all "SELECT note !~ 'a.*' FROM sensors" \
  nx_one "SELECT note !~ 'a.*' FROM sensors WHERE id = 1" \
  nx_none "SELECT note !~ 'a.*' FROM sensors WHERE id > 100" \
  nx_eta "SELECT note !~ '.*eta' FROM sensors" \
  nx_loc "SELECT location !~ 'mad.*' FROM sensors" \
  bd_all "SELECT id & id FROM sensors" \
  bd_one "SELECT id & id FROM sensors WHERE id = 1" \
  bd_none "SELECT id & id FROM sensors WHERE id > 100" \
  bd_flags "SELECT id & flags FROM sensors" \
  bd_rev "SELECT flags & id FROM sensors" \
  vb_all "SELECT id | id FROM sensors" \
  vb_one "SELECT id | id FROM sensors WHERE id = 1" \
  vb_none "SELECT id | id FROM sensors WHERE id > 100" \
  vb_flags "SELECT id | flags FROM sensors" \
  vb_rev "SELECT flags | id FROM sensors" \
  vx_all "SELECT id ^ id FROM sensors" \
  vx_one "SELECT id ^ id FROM sensors WHERE id = 1" \
  vx_none "SELECT id ^ id FROM sensors WHERE id > 100" \
  vx_flags "SELECT id ^ flags FROM sensors" \
  vx_rev "SELECT flags ^ id FROM sensors" \
  qe_all "SELECT id = id FROM sensors" \
  qe_one "SELECT id = id FROM sensors WHERE id = 1" \
  qe_none "SELECT id = id FROM sensors WHERE id > 100" \
  qe_flags "SELECT id = flags FROM sensors" \
  qe_rev "SELECT flags = id FROM sensors" \
  qe_note "SELECT note = note FROM sensors" \
  nq_all "SELECT id <> id FROM sensors" \
  nq_one "SELECT id <> id FROM sensors WHERE id = 1" \
  nq_none "SELECT id <> id FROM sensors WHERE id > 100" \
  nq_flags "SELECT id <> flags FROM sensors" \
  nq_rev "SELECT flags <> id FROM sensors" \
  nq_note "SELECT note <> note FROM sensors" \
  xl_all "SELECT id < id FROM sensors" \
  xl_one "SELECT id < id FROM sensors WHERE id = 1" \
  xl_none "SELECT id < id FROM sensors WHERE id > 100" \
  xl_flags "SELECT id < flags FROM sensors" \
  xl_rev "SELECT flags < id FROM sensors" \
  xl_note "SELECT note < note FROM sensors" \
  xg_all "SELECT id > id FROM sensors" \
  xg_one "SELECT id > id FROM sensors WHERE id = 1" \
  xg_none "SELECT id > id FROM sensors WHERE id > 100" \
  xg_flags "SELECT id > flags FROM sensors" \
  xg_rev "SELECT flags > id FROM sensors" \
  xg_note "SELECT note > note FROM sensors" \
  zq_all "SELECT id >= id FROM sensors" \
  zq_one "SELECT id >= id FROM sensors WHERE id = 1" \
  zq_none "SELECT id >= id FROM sensors WHERE id > 100" \
  zq_flags "SELECT id >= flags FROM sensors" \
  zq_rev "SELECT flags >= id FROM sensors" \
  zq_note "SELECT note >= note FROM sensors" \
  yl_all "SELECT id <= id FROM sensors" \
  yl_one "SELECT id <= id FROM sensors WHERE id = 1" \
  yl_none "SELECT id <= id FROM sensors WHERE id > 100" \
  yl_flags "SELECT id <= flags FROM sensors" \
  yl_rev "SELECT flags <= id FROM sensors" \
  yl_note "SELECT note <= note FROM sensors" \
  yn_all "SELECT id != id FROM sensors" \
  yn_one "SELECT id != id FROM sensors WHERE id = 1" \
  yn_none "SELECT id != id FROM sensors WHERE id > 100" \
  yn_flags "SELECT id != flags FROM sensors" \
  yn_rev "SELECT flags != id FROM sensors" \
  yn_note "SELECT note != note FROM sensors" \
  zs_all "SELECT id::string FROM sensors" \
  zs_one "SELECT id::string FROM sensors WHERE id = 1" \
  zs_none "SELECT id::string FROM sensors WHERE id > 100" \
  zs_flags "SELECT flags::string FROM sensors" \
  zs_note "SELECT note::string FROM sensors" \
  zl_all "SELECT id::long FROM sensors" \
  zl_qualified_id "SELECT s.id::long FROM sensors AS s ORDER BY s.ts" \
  zl_one "SELECT id::long FROM sensors WHERE id = 1" \
  zl_none "SELECT id::long FROM sensors WHERE id > 100" \
  zl_flags "SELECT flags::long FROM sensors" \
  zl_note "SELECT note::long FROM sensors" \
  zi_all "SELECT id::int FROM sensors" \
  zi_one "SELECT id::int FROM sensors WHERE id = 1" \
  zi_none "SELECT id::int FROM sensors WHERE id > 100" \
  zi_flags "SELECT flags::int FROM sensors" \
  zi_note "SELECT note::int FROM sensors" \
  zd_all "SELECT id::double FROM sensors" \
  zd_one "SELECT id::double FROM sensors WHERE id = 1" \
  zd_none "SELECT id::double FROM sensors WHERE id > 100" \
  zd_flags "SELECT flags::double FROM sensors" \
  zd_note "SELECT note::double FROM sensors" \
  zd_reading "SELECT reading::double FROM sensors" \
  zf_all "SELECT id::float FROM sensors" \
  zf_upper "SELECT id::FLOAT FROM sensors" \
  zf_one "SELECT id::float FROM sensors WHERE id = 1" \
  zf_none "SELECT id::float FROM sensors WHERE id > 100" \
  zf_flags "SELECT flags::float FROM sensors" \
  zf_note "SELECT note::float FROM sensors" \
  zf_reading "SELECT reading::float FROM sensors" \
  zf_score "SELECT score::float FROM sensors" \
  zb_all "SELECT id::boolean FROM sensors" \
  zb_upper "SELECT id::BOOLEAN FROM sensors" \
  zb_one "SELECT id::boolean FROM sensors WHERE id = 1" \
  zb_none "SELECT id::boolean FROM sensors WHERE id > 100" \
  zb_ok "SELECT ok::boolean FROM sensors" \
  zb_flags "SELECT flags::boolean FROM sensors" \
  zb_note "SELECT note::boolean FROM sensors" \
  zx_all "SELECT id::byte FROM sensors" \
  zx_upper "SELECT id::BYTE FROM sensors" \
  zx_one "SELECT id::byte FROM sensors WHERE id = 1" \
  zx_none "SELECT id::byte FROM sensors WHERE id > 100" \
  zx_flags "SELECT flags::byte FROM sensors" \
  zx_note "SELECT note::byte FROM sensors" \
  zx_b "SELECT b::byte FROM sensors" \
  zh_all "SELECT id::short FROM sensors" \
  zh_upper "SELECT id::SHORT FROM sensors" \
  zh_one "SELECT id::short FROM sensors WHERE id = 1" \
  zh_none "SELECT id::short FROM sensors WHERE id > 100" \
  zh_flags "SELECT flags::short FROM sensors" \
  zh_note "SELECT note::short FROM sensors" \
  zh_code "SELECT code::short FROM sensors" \
  zc_all "SELECT id::char FROM sensors" \
  zc_upper "SELECT id::CHAR FROM sensors" \
  zc_one "SELECT id::char FROM sensors WHERE id = 1" \
  zc_none "SELECT id::char FROM sensors WHERE id > 100" \
  zc_ch "SELECT ch::char FROM sensors" \
  zc_note "SELECT note::char FROM sensors" \
  zm_all "SELECT location::symbol FROM sensors" \
  zm_upper "SELECT location::SYMBOL FROM sensors" \
  zm_one "SELECT location::symbol FROM sensors WHERE id = 1" \
  zm_none "SELECT location::symbol FROM sensors WHERE id > 100" \
  zm_note "SELECT note::symbol FROM sensors" \
  zm_id "SELECT id::symbol FROM sensors" \
  zm_ch "SELECT ch::symbol FROM sensors" \
  zv_note "SELECT note::varchar FROM sensors" \
  zv_upper "SELECT note::VARCHAR FROM sensors" \
  zv_one "SELECT note::varchar FROM sensors WHERE id = 1" \
  zv_none "SELECT note::varchar FROM sensors WHERE id > 100" \
  zv_location "SELECT location::varchar FROM sensors" \
  zv_id "SELECT id::varchar FROM sensors" \
  zv_ch "SELECT ch::varchar FROM sensors" \
  zv_tag "SELECT tag::varchar FROM sensors" \
  zw_all "SELECT id::date FROM sensors" \
  zw_upper "SELECT id::DATE FROM sensors" \
  zw_one "SELECT id::date FROM sensors WHERE id = 1" \
  zw_none "SELECT id::date FROM sensors WHERE id > 100" \
  zw_day "SELECT day::date FROM sensors" \
  zw_ts "SELECT ts::date FROM sensors" \
  zw_note "SELECT note::date FROM sensors" \
  zw_flags "SELECT flags::date FROM sensors" \
  zt_all "SELECT id::timestamp FROM sensors" \
  zt_upper "SELECT id::TIMESTAMP FROM sensors" \
  zt_one "SELECT id::timestamp FROM sensors WHERE id = 1" \
  zt_none "SELECT id::timestamp FROM sensors WHERE id > 100" \
  zt_ts "SELECT ts::timestamp FROM sensors" \
  zt_day "SELECT day::timestamp FROM sensors" \
  zt_note "SELECT note::timestamp FROM sensors" \
  zt_flags "SELECT flags::timestamp FROM sensors" \
  ky_flags "SELECT kurtosis_samp(flags) FROM sensors" \
  ky_one "SELECT kurtosis_samp(flags) FROM sensors WHERE id = 1" \
  ky_none "SELECT kurtosis_samp(flags) FROM sensors WHERE id > 100" \
  ky_read "SELECT kurtosis_samp(reading) FROM sensors" \
  ky_score "SELECT kurtosis_samp(score) FROM sensors" \
  ky_byte "SELECT kurtosis_samp(b) FROM sensors" \
  ky_code "SELECT kurtosis_samp(code) FROM sensors" \
  ky_id "SELECT kurtosis_samp(id) FROM sensors" \
  ky_idpos "SELECT kurtosis_samp(id) FROM sensors WHERE id > 0" \
  ky_flagpos "SELECT kurtosis_samp(flags) FROM sensors WHERE flags > 0" \
  ky_grp "SELECT kurtosis_samp(flags) FROM sensors GROUP BY location ORDER BY location" \
  ky_read_grp "SELECT kurtosis_samp(reading) FROM sensors GROUP BY location ORDER BY location" \
  ky_lim0 "SELECT kurtosis_samp(flags) FROM sensors LIMIT 0" \
  ky_case "SELECT KURTOSIS_SAMP(flags) FROM sensors" \
  ky_day "SELECT kurtosis_samp(day) FROM sensors" \
  ky_ts "SELECT kurtosis_samp(ts) FROM sensors" \
  ku_flags "SELECT kurtosis(flags) FROM sensors" \
  ku_one "SELECT kurtosis(flags) FROM sensors WHERE id = 1" \
  ku_none "SELECT kurtosis(flags) FROM sensors WHERE id > 100" \
  ku_read "SELECT kurtosis(reading) FROM sensors" \
  ku_score "SELECT kurtosis(score) FROM sensors" \
  ku_byte "SELECT kurtosis(b) FROM sensors" \
  ku_code "SELECT kurtosis(code) FROM sensors" \
  ku_id "SELECT kurtosis(id) FROM sensors" \
  ku_idpos "SELECT kurtosis(id) FROM sensors WHERE id > 0" \
  ku_flagpos "SELECT kurtosis(flags) FROM sensors WHERE flags > 0" \
  ku_grp "SELECT kurtosis(flags) FROM sensors GROUP BY location ORDER BY location" \
  ku_read_grp "SELECT kurtosis(reading) FROM sensors GROUP BY location ORDER BY location" \
  ku_lim0 "SELECT kurtosis(flags) FROM sensors LIMIT 0" \
  ku_case "SELECT KURTOSIS(flags) FROM sensors" \
  ku_day "SELECT kurtosis(day) FROM sensors" \
  ku_ts "SELECT kurtosis(ts) FROM sensors" \
  na_qualified_ts "SELECT nanos(s.ts) FROM sensors AS s" \
  na_ts "SELECT nanos(ts) FROM sensors" \
  na_day "SELECT nanos(day) FROM sensors" \
  na_id "SELECT nanos(id) FROM sensors" \
  na_flags "SELECT nanos(flags) FROM sensors" \
  na_one "SELECT nanos(ts) FROM sensors WHERE id = 1" \
  na_none "SELECT nanos(ts) FROM sensors WHERE id > 100" \
  na_lim0 "SELECT nanos(ts) FROM sensors LIMIT 0" \
  na_case "SELECT NANOS(ts) FROM sensors" \
  uc_qualified_ts "SELECT to_utc(s.ts, 'UTC') FROM sensors AS s" \
  uc_utc "SELECT to_utc(ts, 'UTC') FROM sensors" \
  uc_case "SELECT TO_UTC(ts, 'UTC') FROM sensors" \
  uc_mad "SELECT to_utc(ts, 'Europe/Madrid') FROM sensors" \
  uc_one "SELECT to_utc(ts, 'Europe/Madrid') FROM sensors WHERE id = 1" \
  uc_ny "SELECT to_utc(ts, 'America/New_York') FROM sensors" \
  uc_day "SELECT to_utc(day, 'UTC') FROM sensors" \
  uc_dmad "SELECT to_utc(day, 'Europe/Madrid') FROM sensors" \
  uc_id "SELECT to_utc(id, 'UTC') FROM sensors" \
  uc_flags "SELECT to_utc(flags, 'UTC') FROM sensors" \
  uc_none "SELECT to_utc(ts, 'UTC') FROM sensors WHERE id > 100" \
  uc_lim0 "SELECT to_utc(ts, 'UTC') FROM sensors LIMIT 0" \
  tz_utc "SELECT to_timezone(ts, 'UTC') FROM sensors" \
  tz_case "SELECT TO_TIMEZONE(ts, 'UTC') FROM sensors" \
  tz_qualified_ts "SELECT to_timezone(s.ts, 'Europe/Madrid') FROM sensors AS s" \
  tz_mad "SELECT to_timezone(ts, 'Europe/Madrid') FROM sensors" \
  tz_one "SELECT to_timezone(ts, 'Europe/Madrid') FROM sensors WHERE id = 1" \
  tz_ny "SELECT to_timezone(ts, 'America/New_York') FROM sensors" \
  tz_day "SELECT to_timezone(day, 'UTC') FROM sensors" \
  tz_dmad "SELECT to_timezone(day, 'Europe/Madrid') FROM sensors" \
  tz_dny "SELECT to_timezone(day, 'America/New_York') FROM sensors" \
  tz_id "SELECT to_timezone(id, 'UTC') FROM sensors" \
  tz_flags "SELECT to_timezone(flags, 'UTC') FROM sensors" \
  tz_none "SELECT to_timezone(ts, 'UTC') FROM sensors WHERE id > 100" \
  tz_lim0 "SELECT to_timezone(ts, 'UTC') FROM sensors LIMIT 0" \
  pg_qualified_note "SELECT to_pg_date(s.note) FROM sensors AS s" \
  pg_lit "SELECT to_pg_date('2020-01-02') FROM sensors LIMIT 1" \
  pg_case "SELECT TO_PG_DATE('2020-01-02') FROM sensors LIMIT 1" \
  pg_epoch "SELECT to_pg_date('1970-01-01') FROM sensors LIMIT 1" \
  pg_prev "SELECT to_pg_date('1969-12-31') FROM sensors LIMIT 1" \
  pg_june "SELECT to_pg_date('2020-06-15') FROM sensors LIMIT 1" \
  pg_time "SELECT to_pg_date('2020-01-02 03:04:05') FROM sensors LIMIT 1" \
  pg_iso "SELECT to_pg_date('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1" \
  pg_empty "SELECT to_pg_date('') FROM sensors LIMIT 1" \
  pg_nope "SELECT to_pg_date('nope') FROM sensors LIMIT 1" \
  pg_null "SELECT to_pg_date(null) FROM sensors LIMIT 1" \
  pg_note "SELECT to_pg_date(note) FROM sensors" \
  pg_ch "SELECT to_pg_date(ch) FROM sensors" \
  pg_loc "SELECT to_pg_date(location) FROM sensors" \
  pg_tag "SELECT to_pg_date(tag) FROM sensors" \
  pg_one "SELECT to_pg_date(note) FROM sensors WHERE id = 1" \
  pg_none "SELECT to_pg_date(note) FROM sensors WHERE id > 100" \
  pg_lim0 "SELECT to_pg_date(note) FROM sensors LIMIT 0" \
  sm_all "SELECT current_schema() FROM sensors" \
  sm_case "SELECT CURRENT_SCHEMA() FROM sensors" \
  sm_one "SELECT current_schema() FROM sensors WHERE id = 1" \
  sm_none "SELECT current_schema() FROM sensors WHERE id > 100" \
  sm_lim0 "SELECT current_schema() FROM sensors LIMIT 0" \
  db_all "SELECT current_database() FROM sensors" \
  db_case "SELECT CURRENT_DATABASE() FROM sensors" \
  db_one "SELECT current_database() FROM sensors WHERE id = 1" \
  db_none "SELECT current_database() FROM sensors WHERE id > 100" \
  db_lim0 "SELECT current_database() FROM sensors LIMIT 0" \
  cu_all "SELECT current_user() FROM sensors" \
  cu_case "SELECT CURRENT_USER() FROM sensors" \
  cu_one "SELECT current_user() FROM sensors WHERE id = 1" \
  cu_none "SELECT current_user() FROM sensors WHERE id > 100" \
  cu_lim0 "SELECT current_user() FROM sensors LIMIT 0" \
  su_all "SELECT session_user() FROM sensors" \
  su_case "SELECT SESSION_USER() FROM sensors" \
  su_one "SELECT session_user() FROM sensors WHERE id = 1" \
  su_none "SELECT session_user() FROM sensors WHERE id > 100" \
  su_lim0 "SELECT session_user() FROM sensors LIMIT 0" \
  cg_all "SELECT current_catalog() FROM sensors" \
  cg_case "SELECT CURRENT_CATALOG() FROM sensors" \
  cg_one "SELECT current_catalog() FROM sensors WHERE id = 1" \
  cg_none "SELECT current_catalog() FROM sensors WHERE id > 100" \
  cg_lim0 "SELECT current_catalog() FROM sensors LIMIT 0" \
  vn_all "SELECT version() FROM sensors" \
  vn_case "SELECT VERSION() FROM sensors" \
  vn_one "SELECT version() FROM sensors WHERE id = 1" \
  vn_none "SELECT version() FROM sensors WHERE id > 100" \
  vn_lim0 "SELECT version() FROM sensors LIMIT 0" \
  pr_all "SELECT pg_is_in_recovery() FROM sensors" \
  pr_case "SELECT PG_IS_IN_RECOVERY() FROM sensors" \
  pr_one "SELECT pg_is_in_recovery() FROM sensors WHERE id = 1" \
  pr_none "SELECT pg_is_in_recovery() FROM sensors WHERE id > 100" \
  pr_lim0 "SELECT pg_is_in_recovery() FROM sensors LIMIT 0" \
  ft_lit "SELECT format_type(20, 0) FROM sensors" \
  ft_qualified_flags "SELECT format_type(s.flags, s.flags) FROM sensors AS s ORDER BY s.ts" \
  ft_case "SELECT FORMAT_TYPE(20, 0) FROM sensors" \
  ft_neg "SELECT format_type(1114, -1) FROM sensors LIMIT 1" \
  ft_flags "SELECT format_type(flags, 0) FROM sensors WHERE id = 1" \
  ft_note "SELECT format_type(note, 0) FROM sensors" \
  ft_byte "SELECT format_type(b, 0) FROM sensors" \
  ft_code "SELECT format_type(code, 0) FROM sensors" \
  ft_ch "SELECT format_type(ch, 0) FROM sensors" \
  ft_loc "SELECT format_type(location, 0) FROM sensors LIMIT 1" \
  ft_tag "SELECT format_type(tag, 0) FROM sensors LIMIT 1" \
  ft_zflags "SELECT format_type(0, flags) FROM sensors LIMIT 1" \
  ft_znote "SELECT format_type(0, note) FROM sensors LIMIT 1" \
  ft_zbyte "SELECT format_type(0, b) FROM sensors LIMIT 1" \
  ft_ztag "SELECT format_type(0, tag) FROM sensors LIMIT 1" \
  ft_null "SELECT format_type(null, null) FROM sensors LIMIT 1" \
  ft_none "SELECT format_type(20, 0) FROM sensors WHERE id > 100" \
  ft_lim0 "SELECT format_type(20, 0) FROM sensors LIMIT 0" \
  rr_note "SELECT regexp_replace(note, 'a', 'b') FROM sensors" \
  rr_qualified_note "SELECT regexp_replace(s.note, 'a', 'A') FROM sensors AS s" \
  rr_case "SELECT REGEXP_REPLACE(note, 'a', 'b') FROM sensors" \
  rr_one "SELECT regexp_replace(note, 'a', 'b') FROM sensors WHERE id = 1" \
  rr_none "SELECT regexp_replace(note, 'a', 'b') FROM sensors WHERE id > 100" \
  rr_lim0 "SELECT regexp_replace(note, 'a', 'b') FROM sensors LIMIT 0" \
  rr_null "SELECT regexp_replace(null, 'a', 'b') FROM sensors LIMIT 1" \
  rr_pat "SELECT regexp_replace(note, null, 'b') FROM sensors" \
  rr_rep "SELECT regexp_replace(note, 'a', null) FROM sensors" \
  rr_lit "SELECT regexp_replace('alpha', 'a', 'b') FROM sensors LIMIT 1" \
  regexp_replace_all_matches "SELECT regexp_replace('banana', 'a', 'x') FROM sensors LIMIT 1" \
  regexp_replace_capture_one "SELECT regexp_replace('alpha', '(ph)', '<\$1>') FROM sensors LIMIT 1" \
  regexp_replace_capture_zero "SELECT regexp_replace('alpha', '(ph)', '\$0') FROM sensors LIMIT 1" \
  regexp_replace_capture_reorder_unicode "SELECT regexp_replace('βeta 東京', '(β)(eta)', '\$2-\$1') FROM sensors LIMIT 1" \
  regexp_replace_capture_named "SELECT regexp_replace('alpha', '(?<x>a)', '\${x}') FROM sensors LIMIT 1" \
  regexp_replace_replacement_escape "SELECT regexp_replace('alpha', '(a)', '\\\$1') FROM sensors LIMIT 1" \
  regexp_replace_optional_capture "SELECT regexp_replace('b', '(a)?b', '[\$1]') FROM sensors LIMIT 1" \
  regexp_replace_invalid_group_without_match "SELECT regexp_replace('zzz', '(a)', '\$2') FROM sensors LIMIT 1" \
  regexp_replace_greedy_group_number "SELECT regexp_replace('alpha', '(a)', '\$11') FROM sensors LIMIT 1" \
  regexp_replace_lookbehind_pattern "SELECT regexp_replace('foo 123 foo 456', '(?<=foo )\\d+', 'N') FROM sensors LIMIT 1" \
  regexp_replace_column_unicode "SELECT id, regexp_replace(note, '(β)', '<\$1>') FROM sensors ORDER BY id" \
  regexp_replace_group_by_capture "SELECT regexp_replace(note, '(a)', '<\$1>') AS changed FROM sensors GROUP BY note ORDER BY changed" \
  quoted_filter "SELECT id, note FROM sensors WHERE note ~ '^\\Qalpha\\E$' ORDER BY id" \
  quoted_replace "SELECT regexp_replace('a.b+c', '\\Qa.b+c\\E', 'X') FROM sensors LIMIT 1" \
  quoted_class_replace "SELECT regexp_replace('a', '[\\Qa\\E]', 'X') FROM sensors LIMIT 1" \
  horizontal_class "SELECT id, note FROM sensors WHERE note ~ '^[\\H]+$' ORDER BY id" \
  horizontal_class_union "SELECT id, note FROM sensors WHERE note ~ '^[a\\H]+$' ORDER BY id" \
  horizontal_complement_class "SELECT id, note FROM sensors WHERE note ~ '^[^\\H]*$' ORDER BY id" \
  anchor_upper_Z "SELECT id, note FROM sensors WHERE note ~ '\\Z' ORDER BY id" \
  anchor_lower_z "SELECT id, note FROM sensors WHERE note ~ '\\z' ORDER BY id" \
  basic_latin_block "SELECT id, note FROM sensors WHERE note ~ '\\p{InBasic_Latin}+' ORDER BY id" \
  greek_script_property "SELECT id, note FROM sensors WHERE note ~ '\\p{sc=Greek}+' ORDER BY id" \
  quoted_projection "SELECT note ~ '^\\Qalpha\\E$' FROM sensors ORDER BY id" \
  horizontal_projection "SELECT note ~ '^[\\H]+$' FROM sensors ORDER BY id" \
  cw_ver "SELECT current_setting('server_version') FROM sensors" \
  cw_case "SELECT CURRENT_SETTING('server_version') FROM sensors LIMIT 1" \
  cw_one "SELECT current_setting('server_version') FROM sensors WHERE id = 1" \
  cw_none "SELECT current_setting('server_version') FROM sensors WHERE id > 100" \
  cw_lim0 "SELECT current_setting('server_version') FROM sensors LIMIT 0" \
  cw_null "SELECT current_setting(null) FROM sensors LIMIT 1" \
  cw_empty "SELECT current_setting('') FROM sensors LIMIT 1" \
  cw_wal "SELECT current_setting('cairo.wal.enabled.default') FROM sensors LIMIT 1" \
  cw_bind "SELECT current_setting('http.bind.to') FROM sensors LIMIT 1" \
  cw_num "SELECT current_setting('server_version_num') FROM sensors LIMIT 1" \
  pk_lit "SELECT pg_get_partkeydef(1) FROM sensors" \
  pk_case "SELECT PG_GET_PARTKEYDEF(1) FROM sensors LIMIT 1" \
  pk_id1 "SELECT pg_get_partkeydef(1) FROM sensors WHERE id = 1" \
  pk_none "SELECT pg_get_partkeydef(1) FROM sensors WHERE id > 100" \
  pk_lim0 "SELECT pg_get_partkeydef(1) FROM sensors LIMIT 0" \
  pk_null "SELECT pg_get_partkeydef(null) FROM sensors LIMIT 1" \
  pk_flags "SELECT pg_get_partkeydef(flags) FROM sensors LIMIT 1" \
  pk_note "SELECT pg_get_partkeydef(note) FROM sensors" \
  pk_byte "SELECT pg_get_partkeydef(b) FROM sensors LIMIT 1" \
  pk_code "SELECT pg_get_partkeydef(code) FROM sensors LIMIT 1" \
  pk_ch "SELECT pg_get_partkeydef(ch) FROM sensors LIMIT 1" \
  pk_loc "SELECT pg_get_partkeydef(location) FROM sensors LIMIT 1" \
  pk_tag "SELECT pg_get_partkeydef(tag) FROM sensors LIMIT 1" \
  pk_alpha "SELECT pg_get_partkeydef('alpha') FROM sensors LIMIT 1" \
  pk_empty "SELECT pg_get_partkeydef('') FROM sensors LIMIT 1" \
  pk_neg "SELECT pg_get_partkeydef(-1) FROM sensors LIMIT 1" \
  gx_note "SELECT pg_get_expr(note, 1) FROM sensors" \
  gx_case "SELECT PG_GET_EXPR(note, 1) FROM sensors LIMIT 1" \
  gx_one "SELECT pg_get_expr(note, 1) FROM sensors WHERE id = 1" \
  gx_none "SELECT pg_get_expr(note, 1) FROM sensors WHERE id > 100" \
  gx_lim0 "SELECT pg_get_expr(note, 1) FROM sensors LIMIT 0" \
  gx_flags "SELECT pg_get_expr(note, flags) FROM sensors" \
  gx_alpha "SELECT pg_get_expr('alpha', 1) FROM sensors LIMIT 1" \
  gx_n1 "SELECT pg_get_expr(null, 1) FROM sensors LIMIT 1" \
  gx_nn "SELECT pg_get_expr(note, null) FROM sensors LIMIT 1" \
  gx_both "SELECT pg_get_expr(null, null) FROM sensors LIMIT 1" \
  gx_loc "SELECT pg_get_expr(location, 1) FROM sensors LIMIT 1" \
  gx_tag "SELECT pg_get_expr(tag, 1) FROM sensors LIMIT 1" \
  gx_ch "SELECT pg_get_expr(ch, 1) FROM sensors LIMIT 1" \
  gx_byte "SELECT pg_get_expr(note, b) FROM sensors LIMIT 1" \
  gx_code "SELECT pg_get_expr(note, code) FROM sensors LIMIT 1" \
  gx_neg "SELECT pg_get_expr(note, -1) FROM sensors LIMIT 1" \
  gx_true "SELECT pg_get_expr(note, 1, true) FROM sensors LIMIT 1" \
  gx_false "SELECT pg_get_expr(note, 1, false) FROM sensors LIMIT 1" \
  gx_tn "SELECT pg_get_expr(note, 1, null) FROM sensors LIMIT 1" \
  gx_ok "SELECT pg_get_expr(note, 1, ok) FROM sensors" \
  nm_24 "SELECT netmask('192.168.1.1/24') FROM sensors LIMIT 1" \
  nm_qualified_tag "SELECT netmask(s.tag) FROM sensors AS s ORDER BY s.ts" \
  nm_8 "SELECT netmask('10.0.0.1/8') FROM sensors LIMIT 1" \
  nm_16 "SELECT netmask('1.2.3.4/16') FROM sensors LIMIT 1" \
  nm_1 "SELECT netmask('1.2.3.4/1') FROM sensors LIMIT 1" \
  nm_7 "SELECT netmask('1.2.3.4/7') FROM sensors LIMIT 1" \
  nm_31 "SELECT netmask('1.2.3.4/31') FROM sensors LIMIT 1" \
  nm_32 "SELECT netmask('192.168.1.1/32') FROM sensors LIMIT 1" \
  nm_host "SELECT netmask('192.168.1.1') FROM sensors LIMIT 1" \
  nm_dotted "SELECT netmask('255.255.255.0') FROM sensors LIMIT 1" \
  nm_empty "SELECT netmask('') FROM sensors LIMIT 1" \
  nm_nope "SELECT netmask('nope') FROM sensors LIMIT 1" \
  nm_zero "SELECT netmask('192.168.1.1/0') FROM sensors LIMIT 1" \
  nm_33 "SELECT netmask('192.168.1.1/33') FROM sensors LIMIT 1" \
  nm_neg "SELECT netmask('192.168.1.1/-1') FROM sensors LIMIT 1" \
  nm_trail "SELECT netmask('192.168.1.1/24 ') FROM sensors LIMIT 1" \
  nm_null "SELECT netmask(null) FROM sensors LIMIT 1" \
  nm_lead "SELECT netmask(' 192.168.1.1/24') FROM sensors LIMIT 1" \
  nm_case "SELECT NETMASK('192.168.1.1/24') FROM sensors LIMIT 1" \
  nm_one "SELECT netmask('192.168.1.1/24') FROM sensors WHERE id = 1" \
  nm_none "SELECT netmask('192.168.1.1/24') FROM sensors WHERE id > 100" \
  nm_lim0 "SELECT netmask('192.168.1.1/24') FROM sensors LIMIT 0" \
  nm_note "SELECT netmask(note) FROM sensors" \
  nm_loc "SELECT netmask(location) FROM sensors" \
  gd_zero "SELECT geo_distance_meters(0, 0, 0, 0) FROM sensors LIMIT 1" \
  gd_qualified_flags "SELECT geo_distance_meters(s.flags, s.flags, s.flags, s.flags) FROM sensors AS s ORDER BY s.ts" \
  gd_one "SELECT geo_distance_meters(0, 0, 0, 1) FROM sensors LIMIT 1" \
  gd_mad "SELECT geo_distance_meters(41.0, 2.0, 40.0, -3.0) FROM sensors LIMIT 1" \
  gd_case "SELECT GEO_DISTANCE_METERS(0, 0, 0, 1) FROM sensors LIMIT 1" \
  gd_id1 "SELECT geo_distance_meters(0, 0, 0, 1) FROM sensors WHERE id = 1" \
  gd_none "SELECT geo_distance_meters(0, 0, 0, 1) FROM sensors WHERE id > 100" \
  gd_lim0 "SELECT geo_distance_meters(0, 0, 0, 1) FROM sensors LIMIT 0" \
  gd_read "SELECT geo_distance_meters(reading, reading, reading, reading) FROM sensors" \
  gd_id "SELECT geo_distance_meters(id, id, id, id) FROM sensors" \
  gd_n1 "SELECT geo_distance_meters(null, 0, 0, 0) FROM sensors LIMIT 1" \
  gd_n2 "SELECT geo_distance_meters(0, null, 0, 0) FROM sensors LIMIT 1" \
  gd_score "SELECT geo_distance_meters(0, score, 0, 1) FROM sensors LIMIT 1" \
  gd_flags "SELECT geo_distance_meters(0, 0, 0, flags) FROM sensors LIMIT 1" \
  gd_byte "SELECT geo_distance_meters(0, b, 0, 1) FROM sensors LIMIT 1" \
  gd_sc2 "SELECT geo_distance_meters(score, 0, score, 1) FROM sensors" \
  gw_in "SELECT geo_within_radius_latlon(0, 0, 0, 1, 200000) FROM sensors LIMIT 1" \
  gw_qualified_id "SELECT geo_within_radius_latlon(s.id, s.id, s.id, s.id, s.id) FROM sensors AS s ORDER BY s.ts" \
  gw_out "SELECT geo_within_radius_latlon(0, 0, 0, 1, 100000) FROM sensors LIMIT 1" \
  gw_eq "SELECT geo_within_radius_latlon(0, 0, 0, 1, 111320) FROM sensors LIMIT 1" \
  gw_zero "SELECT geo_within_radius_latlon(0, 0, 0, 0, 0) FROM sensors LIMIT 1" \
  gw_mad "SELECT geo_within_radius_latlon(41.0, 2.0, 40.0, -3.0, 500000) FROM sensors LIMIT 1" \
  gw_far "SELECT geo_within_radius_latlon(41.0, 2.0, 40.0, -3.0, 400000) FROM sensors LIMIT 1" \
  gw_case "SELECT GEO_WITHIN_RADIUS_LATLON(0, 0, 0, 1, 200000) FROM sensors LIMIT 1" \
  gw_id1 "SELECT geo_within_radius_latlon(0, 0, 0, 1, 200000) FROM sensors WHERE id = 1" \
  gw_none "SELECT geo_within_radius_latlon(0, 0, 0, 1, 200000) FROM sensors WHERE id > 100" \
  gw_lim0 "SELECT geo_within_radius_latlon(0, 0, 0, 1, 200000) FROM sensors LIMIT 0" \
  gw_read "SELECT geo_within_radius_latlon(reading, reading, reading, reading, 1) FROM sensors" \
  gw_null "SELECT geo_within_radius_latlon(null, 0, 0, 1, 1) FROM sensors LIMIT 1" \
  gw_hi "SELECT geo_within_radius_latlon(0, score, 0, 1, 30000) FROM sensors LIMIT 1" \
  gw_lo "SELECT geo_within_radius_latlon(0, score, 0, 1, 20000) FROM sensors LIMIT 1" \
  wn_in "SELECT within_radius(0, 0, 3, 4, 5) FROM sensors LIMIT 1" \
  wn_qualified_id "SELECT within_radius(s.id, s.id, s.id, s.id, s.id) FROM sensors AS s ORDER BY s.ts" \
  wn_out "SELECT within_radius(0, 0, 3, 4, 4) FROM sensors LIMIT 1" \
  wn_zero "SELECT within_radius(0, 0, 0, 0, 0) FROM sensors LIMIT 1" \
  wn_neg "SELECT within_radius(0, 0, 3, 4, -1) FROM sensors LIMIT 1" \
  wn_null "SELECT within_radius(null, 0, 0, 0, 1) FROM sensors LIMIT 1" \
  wn_read "SELECT within_radius(reading, reading, reading, reading, 1) FROM sensors" \
  wn_id "SELECT within_radius(id, id, id, id, 0) FROM sensors" \
  wn_case "SELECT WITHIN_RADIUS(0, 0, 3, 4, 5) FROM sensors LIMIT 1" \
  wn_one "SELECT within_radius(0, 0, 3, 4, 5) FROM sensors WHERE id = 1" \
  wn_none "SELECT within_radius(0, 0, 3, 4, 5) FROM sensors WHERE id > 100" \
  wn_lim0 "SELECT within_radius(0, 0, 3, 4, 5) FROM sensors LIMIT 0" \
  wn_score "SELECT within_radius(0, score, 0, 1, 2) FROM sensors LIMIT 1" \
  wb_in "SELECT within_box(0, 0, -1, -1, 1, 1) FROM sensors LIMIT 1" \
  wb_qualified_id "SELECT within_box(s.id, s.id, s.id, s.id, s.id, s.id) FROM sensors AS s ORDER BY s.ts" \
  wb_out "SELECT within_box(2, 0, -1, -1, 1, 1) FROM sensors LIMIT 1" \
  wb_edge "SELECT within_box(1, 1, -1, -1, 1, 1) FROM sensors LIMIT 1" \
  wb_zero "SELECT within_box(0, 0, 0, 0, 0, 0) FROM sensors LIMIT 1" \
  wb_null "SELECT within_box(null, 0, -1, -1, 1, 1) FROM sensors LIMIT 1" \
  wb_read "SELECT within_box(reading, reading, -1, -1, 1, 1) FROM sensors" \
  wb_case "SELECT WITHIN_BOX(0, 0, -1, -1, 1, 1) FROM sensors LIMIT 1" \
  wb_one "SELECT within_box(0, 0, -1, -1, 1, 1) FROM sensors WHERE id = 1" \
  wb_none "SELECT within_box(0, 0, -1, -1, 1, 1) FROM sensors WHERE id > 100" \
  wb_lim0 "SELECT within_box(0, 0, -1, -1, 1, 1) FROM sensors LIMIT 0" \
  wb_score "SELECT within_box(0, score, -1, -2, 1, 2) FROM sensors" \
  wb_id "SELECT within_box(id, id, 0, 0, 1, 1) FROM sensors" \
  mg_mad "SELECT make_geohash(2.0, 41.0, 20) FROM sensors LIMIT 1" \
  mg_qualified_reading "SELECT make_geohash(s.reading, s.reading, 5) FROM sensors AS s ORDER BY s.ts" \
  mg_s "SELECT make_geohash(0, 0, 5) FROM sensors LIMIT 1" \
  mg_bit "SELECT make_geohash(0, 0, 1) FROM sensors LIMIT 1" \
  mg_c2 "SELECT make_geohash(0, 0, 10) FROM sensors LIMIT 1" \
  mg_c5 "SELECT make_geohash(0, 0, 25) FROM sensors LIMIT 1" \
  mg_c12 "SELECT make_geohash(0, 0, 60) FROM sensors LIMIT 1" \
  mg_b2 "SELECT make_geohash(0.0, 0.0, 2) FROM sensors LIMIT 1" \
  mg_b3 "SELECT make_geohash(0.0, 0.0, 3) FROM sensors LIMIT 1" \
  mg_b4 "SELECT make_geohash(0.0, 0.0, 4) FROM sensors LIMIT 1" \
  mg_b6 "SELECT make_geohash(0.0, 0.0, 6) FROM sensors LIMIT 1" \
  mg_c3 "SELECT make_geohash(2.0, 41.0, 15) FROM sensors LIMIT 1" \
  mg_b16 "SELECT make_geohash(2.0, 41.0, 16) FROM sensors LIMIT 1" \
  mg_sw "SELECT make_geohash(-180, -90, 10) FROM sensors LIMIT 1" \
  mg_ne "SELECT make_geohash(180, 90, 10) FROM sensors LIMIT 1" \
  mg_nlon "SELECT make_geohash(null, 0, 5) FROM sensors LIMIT 1" \
  mg_nlat "SELECT make_geohash(0, null, 5) FROM sensors LIMIT 1" \
  mg_read "SELECT make_geohash(reading, reading, 5) FROM sensors" \
  mg_case "SELECT MAKE_GEOHASH(2.0, 41.0, 20) FROM sensors LIMIT 1" \
  mg_one "SELECT make_geohash(2.0, 41.0, 20) FROM sensors WHERE id = 1" \
  mg_none "SELECT make_geohash(2.0, 41.0, 20) FROM sensors WHERE id > 100" \
  mg_lim0 "SELECT make_geohash(2.0, 41.0, 20) FROM sensors LIMIT 0" \
  mg_ez "SELECT make_geohash(-3.0, 40.0, 20) FROM sensors LIMIT 1" \
  mg_int "SELECT make_geohash(2, 41, 20) FROM sensors LIMIT 1" \
  mg_str "SELECT make_geohash('2', '41', 5) FROM sensors LIMIT 1" \
  mg_bitstr "SELECT make_geohash(0, 0, '5') FROM sensors LIMIT 1" \
  mg_score "SELECT make_geohash(0, score, 5) FROM sensors" \
  mg_id "SELECT make_geohash(id, 0, 5) FROM sensors" \
  mg_r20 "SELECT make_geohash(reading, 0, 20) FROM sensors" \
  mg_flags "SELECT make_geohash(flags, 0.0, 5) FROM sensors" \
  mg_ts "SELECT make_geohash(ts, 0, 5) FROM sensors" \
  mg_ts2 "SELECT make_geohash(0, ts, 5) FROM sensors" \
  mg_out "SELECT make_geohash(200.0, reading, 5) FROM sensors" \
  mg_lat "SELECT make_geohash(reading, 100, 5) FROM sensors" \
  mg_neg0 "SELECT make_geohash(-0.0, 0, 5) FROM sensors LIMIT 1" \
  mg_type "SELECT typeof(make_geohash(2.0, 41.0, 20)) FROM sensors LIMIT 1" \
  uu_12 "SELECT to_uuid(1, 2) FROM sensors LIMIT 1" \
  uu_qualified_id "SELECT to_uuid(s.id, s.id) FROM sensors AS s ORDER BY s.ts" \
  uu_00 "SELECT to_uuid(0, 0) FROM sensors LIMIT 1" \
  uu_neg "SELECT to_uuid(-1, -1) FROM sensors LIMIT 1" \
  uu_nlo "SELECT to_uuid(null, 1) FROM sensors LIMIT 1" \
  uu_nhi "SELECT to_uuid(1, null) FROM sensors LIMIT 1" \
  uu_nn "SELECT to_uuid(null, null) FROM sensors LIMIT 1" \
  uu_case "SELECT TO_UUID(1, 2) FROM sensors LIMIT 1" \
  uu_id0 "SELECT to_uuid(id, 0) FROM sensors" \
  uu_id "SELECT to_uuid(id, id) FROM sensors" \
  uu_fl "SELECT to_uuid(flags, id) FROM sensors" \
  uu_str "SELECT to_uuid('1', '2') FROM sensors LIMIT 1" \
  uu_one "SELECT to_uuid(1, 2) FROM sensors WHERE id = 1" \
  uu_none "SELECT to_uuid(1, 2) FROM sensors WHERE id > 100" \
  uu_lim0 "SELECT to_uuid(1, 2) FROM sensors LIMIT 0" \
  uu_256 "SELECT to_uuid(256, 1) FROM sensors LIMIT 1" \
  uu_m2 "SELECT to_uuid(-2, 3) FROM sensors LIMIT 1" \
  uu_bc "SELECT to_uuid(b, code) FROM sensors" \
  uu_ts "SELECT to_uuid(ts, 0) FROM sensors LIMIT 1" \
  uu_type "SELECT typeof(to_uuid(1, 2)) FROM sensors LIMIT 1" \
  je_a1 "SELECT json_extract('{\"a\":1}', '$.a') FROM sensors LIMIT 1" \
  je_beta "SELECT json_extract('{\"a\":\"beta\"}', '$.a') FROM sensors LIMIT 1" \
  je_null "SELECT json_extract('{\"a\":null}', '$.a') FROM sensors LIMIT 1" \
  je_true "SELECT json_extract('{\"a\":true}', '$.a') FROM sensors LIMIT 1" \
  je_neg "SELECT json_extract('{\"n\":-2}', '$.n') FROM sensors LIMIT 1" \
  je_nest "SELECT json_extract('{\"a\":{\"b\":3}}', '$.a.b') FROM sensors LIMIT 1" \
  je_arr "SELECT json_extract('[10,20]', '\$[1]') FROM sensors LIMIT 1" \
  je_miss "SELECT json_extract('{\"a\":1}', '$.missing') FROM sensors LIMIT 1" \
  je_ndoc "SELECT json_extract(null, '$.a') FROM sensors LIMIT 1" \
  je_npath "SELECT json_extract('{\"a\":1}', null) FROM sensors LIMIT 1" \
  je_case "SELECT JSON_EXTRACT('{\"a\":1}', '$.a') FROM sensors LIMIT 1" \
  je_note "SELECT json_extract(note, '$.a') FROM sensors" \
  je_one "SELECT json_extract('{\"a\":1}', '$.a') FROM sensors WHERE id = 1" \
  je_none "SELECT json_extract('{\"a\":1}', '$.a') FROM sensors WHERE id > 100" \
  je_lim0 "SELECT json_extract('{\"a\":1}', '$.a') FROM sensors LIMIT 0" \
  je_num "SELECT json_extract('{\"a\":1.5}', '$.a') FROM sensors LIMIT 1" \
  je_uni "SELECT json_extract('{\"héllo\":\"東京\"}', '$.héllo') FROM sensors LIMIT 1" \
  je_empty "SELECT json_extract('', '$.a') FROM sensors LIMIT 1" \
  je_bad "SELECT json_extract('not json', '$.a') FROM sensors LIMIT 1" \
  je_tag "SELECT json_extract(tag, '$') FROM sensors LIMIT 1" \
  je_qualified_tag "SELECT json_extract(s.tag, '$') FROM sensors AS s ORDER BY s.ts" \
  je_num_suffix "SELECT json_extract('123abc', '$') FROM sensors LIMIT 1" \
  je_type "SELECT typeof(json_extract('{\"a\":1}', '$.a')) FROM sensors LIMIT 1" \
  je_bool "SELECT json_extract('{\"a\":1}', '$.a', 1) FROM sensors" \
  th_null "SELECT to_char(null) FROM sensors LIMIT 1" \
  th_ab "SELECT to_char(from_base64('YWI=')) FROM sensors LIMIT 1" \
  th_case "SELECT TO_CHAR(from_base64('YQ==')) FROM sensors LIMIT 1" \
  th_empty "SELECT to_char(from_base64('')) FROM sensors LIMIT 1" \
  th_bnull "SELECT to_char(from_base64(null)) FROM sensors LIMIT 1" \
  th_nopad "SELECT to_char(from_base64('YWI')) FROM sensors LIMIT 1" \
  th_one "SELECT to_char(from_base64('YWI=')) FROM sensors WHERE id = 1" \
  th_qualified_tag "SELECT to_char(from_base64(s.tag)) FROM sensors AS s WHERE s.id = 1" \
  th_none "SELECT to_char(from_base64('YWI=')) FROM sensors WHERE id > 100" \
  th_lim0 "SELECT to_char(from_base64('YWI=')) FROM sensors LIMIT 0" \
  th_16 "SELECT to_char(from_base64('MDEyMzQ1Njc4OWFiY2RlZg==')) FROM sensors LIMIT 1" \
  th_type "SELECT typeof(to_char(from_base64('YWI='))) FROM sensors LIMIT 1" \
  pv_all "SELECT pg_catalog.version() FROM sensors" \
  pv_case "SELECT pg_catalog.VERSION() FROM sensors LIMIT 1" \
  pv_one "SELECT pg_catalog.version() FROM sensors WHERE id = 1" \
  pv_none "SELECT pg_catalog.version() FROM sensors WHERE id > 100" \
  pv_lim0 "SELECT pg_catalog.version() FROM sensors LIMIT 0" \
  pv_type "SELECT typeof(pg_catalog.version()) FROM sensors LIMIT 1" \
  ub_all "SELECT pg_catalog.pg_get_userbyid(1) FROM sensors" \
  ub_qualified_flags "SELECT pg_catalog.pg_get_userbyid(s.flags) FROM sensors AS s ORDER BY s.ts" \
  ub_zero "SELECT pg_catalog.pg_get_userbyid(0) FROM sensors LIMIT 1" \
  ub_null "SELECT pg_catalog.pg_get_userbyid(null) FROM sensors LIMIT 1" \
  ub_neg "SELECT pg_catalog.pg_get_userbyid(-1) FROM sensors LIMIT 1" \
  ub_case "SELECT pg_catalog.PG_GET_USERBYID(1) FROM sensors LIMIT 1" \
  ub_str "SELECT pg_catalog.pg_get_userbyid('2') FROM sensors LIMIT 1" \
  ub_note "SELECT pg_catalog.pg_get_userbyid(note) FROM sensors LIMIT 1" \
  ub_one "SELECT pg_catalog.pg_get_userbyid(1) FROM sensors WHERE id = 1" \
  ub_none "SELECT pg_catalog.pg_get_userbyid(1) FROM sensors WHERE id > 100" \
  ub_lim0 "SELECT pg_catalog.pg_get_userbyid(1) FROM sensors LIMIT 0" \
  ub_type "SELECT typeof(pg_catalog.pg_get_userbyid(1)) FROM sensors LIMIT 1" \
  tv_all "SELECT pg_catalog.pg_table_is_visible(1) FROM sensors" \
  tv_qualified_flags "SELECT pg_catalog.pg_table_is_visible(s.flags) FROM sensors AS s ORDER BY s.ts" \
  tv_zero "SELECT pg_catalog.pg_table_is_visible(0) FROM sensors LIMIT 1" \
  tv_null "SELECT pg_catalog.pg_table_is_visible(null) FROM sensors LIMIT 1" \
  tv_neg "SELECT pg_catalog.pg_table_is_visible(-1) FROM sensors LIMIT 1" \
  tv_case "SELECT pg_catalog.PG_TABLE_IS_VISIBLE(1) FROM sensors LIMIT 1" \
  tv_str "SELECT pg_catalog.pg_table_is_visible('2') FROM sensors LIMIT 1" \
  tv_note "SELECT pg_catalog.pg_table_is_visible(note) FROM sensors LIMIT 1" \
  tv_one "SELECT pg_catalog.pg_table_is_visible(1) FROM sensors WHERE id = 1" \
  tv_none "SELECT pg_catalog.pg_table_is_visible(1) FROM sensors WHERE id > 100" \
  tv_lim0 "SELECT pg_catalog.pg_table_is_visible(1) FROM sensors LIMIT 0" \
  tv_type "SELECT typeof(pg_catalog.pg_table_is_visible(1)) FROM sensors LIMIT 1" \
  ag_all "SELECT pg_catalog.age(1) FROM sensors" \
  ag_qualified_id "SELECT pg_catalog.age(s.id) FROM sensors AS s ORDER BY s.ts" \
  ag_null "SELECT pg_catalog.age(null) FROM sensors LIMIT 1" \
  ag_neg "SELECT pg_catalog.age(-1) FROM sensors LIMIT 1" \
  ag_str "SELECT pg_catalog.age('2') FROM sensors LIMIT 1" \
  ag_note "SELECT pg_catalog.age(note) FROM sensors LIMIT 1" \
  ag_id "SELECT pg_catalog.age(id) FROM sensors" \
  ag_flags "SELECT pg_catalog.age(flags) FROM sensors LIMIT 1" \
  ag_ts "SELECT pg_catalog.age(ts) FROM sensors LIMIT 1" \
  ag_day "SELECT pg_catalog.age(day) FROM sensors LIMIT 1" \
  ag_case "SELECT pg_catalog.AGE(1) FROM sensors LIMIT 1" \
  ag_one "SELECT pg_catalog.age(1) FROM sensors WHERE id = 1" \
  ag_none "SELECT pg_catalog.age(1) FROM sensors WHERE id > 100" \
  ag_lim0 "SELECT pg_catalog.age(1) FROM sensors LIMIT 0" \
  ag_type "SELECT typeof(pg_catalog.age(1)) FROM sensors LIMIT 1" \
  qs_all "SELECT pg_catalog.current_schema() FROM sensors" \
  qs_case "SELECT pg_catalog.CURRENT_SCHEMA() FROM sensors LIMIT 1" \
  qs_one "SELECT pg_catalog.current_schema() FROM sensors WHERE id = 1" \
  qs_none "SELECT pg_catalog.current_schema() FROM sensors WHERE id > 100" \
  qs_lim0 "SELECT pg_catalog.current_schema() FROM sensors LIMIT 0" \
  qs_type "SELECT typeof(pg_catalog.current_schema()) FROM sensors LIMIT 1" \
  qb_all "SELECT pg_catalog.current_database() FROM sensors" \
  qb_case "SELECT pg_catalog.CURRENT_DATABASE() FROM sensors LIMIT 1" \
  qb_one "SELECT pg_catalog.current_database() FROM sensors WHERE id = 1" \
  qb_none "SELECT pg_catalog.current_database() FROM sensors WHERE id > 100" \
  qb_lim0 "SELECT pg_catalog.current_database() FROM sensors LIMIT 0" \
  qb_type "SELECT typeof(pg_catalog.current_database()) FROM sensors LIMIT 1" \
  ir_all "SELECT pg_catalog.pg_is_in_recovery() FROM sensors" \
  ir_case "SELECT pg_catalog.PG_IS_IN_RECOVERY() FROM sensors LIMIT 1" \
  ir_one "SELECT pg_catalog.pg_is_in_recovery() FROM sensors WHERE id = 1" \
  ir_none "SELECT pg_catalog.pg_is_in_recovery() FROM sensors WHERE id > 100" \
  ir_lim0 "SELECT pg_catalog.pg_is_in_recovery() FROM sensors LIMIT 0" \
  ir_type "SELECT typeof(pg_catalog.pg_is_in_recovery()) FROM sensors LIMIT 1" \
  kf_all "SELECT pg_catalog.pg_get_partkeydef(1) FROM sensors" \
  kf_qualified_flags "SELECT pg_catalog.pg_get_partkeydef(s.flags) FROM sensors AS s ORDER BY s.ts" \
  kf_zero "SELECT pg_catalog.pg_get_partkeydef(0) FROM sensors LIMIT 1" \
  kf_null "SELECT pg_catalog.pg_get_partkeydef(null) FROM sensors LIMIT 1" \
  kf_neg "SELECT pg_catalog.pg_get_partkeydef(-1) FROM sensors LIMIT 1" \
  kf_case "SELECT pg_catalog.PG_GET_PARTKEYDEF(1) FROM sensors LIMIT 1" \
  kf_str "SELECT pg_catalog.pg_get_partkeydef('2') FROM sensors LIMIT 1" \
  kf_note "SELECT pg_catalog.pg_get_partkeydef(note) FROM sensors LIMIT 1" \
  kf_one "SELECT pg_catalog.pg_get_partkeydef(1) FROM sensors WHERE id = 1" \
  kf_none "SELECT pg_catalog.pg_get_partkeydef(1) FROM sensors WHERE id > 100" \
  kf_lim0 "SELECT pg_catalog.pg_get_partkeydef(1) FROM sensors LIMIT 0" \
  kf_type "SELECT typeof(pg_catalog.pg_get_partkeydef(1)) FROM sensors LIMIT 1" \
  ge_all "SELECT pg_catalog.pg_get_expr(note, 1) FROM sensors" \
  ge_qualified_args "SELECT pg_catalog.pg_get_expr(s.note, s.flags) FROM sensors AS s ORDER BY s.ts" \
  ge_qualified_optional "SELECT pg_catalog.pg_get_expr(s.note, s.flags, s.ok) FROM sensors AS s ORDER BY s.ts" \
  ge_case "SELECT pg_catalog.PG_GET_EXPR(note, 1) FROM sensors LIMIT 1" \
  ge_one "SELECT pg_catalog.pg_get_expr(note, 1) FROM sensors WHERE id = 1" \
  ge_none "SELECT pg_catalog.pg_get_expr(note, 1) FROM sensors WHERE id > 100" \
  ge_lim0 "SELECT pg_catalog.pg_get_expr(note, 1) FROM sensors LIMIT 0" \
  ge_alpha "SELECT pg_catalog.pg_get_expr('alpha', 1) FROM sensors LIMIT 1" \
  ge_null "SELECT pg_catalog.pg_get_expr(null, 1) FROM sensors LIMIT 1" \
  ge_nrel "SELECT pg_catalog.pg_get_expr(note, null) FROM sensors LIMIT 1" \
  ge_true "SELECT pg_catalog.pg_get_expr(note, 1, true) FROM sensors LIMIT 1" \
  ge_false "SELECT pg_catalog.pg_get_expr(note, 1, false) FROM sensors LIMIT 1" \
  ge_tnull "SELECT pg_catalog.pg_get_expr(note, 1, null) FROM sensors LIMIT 1" \
  ge_type "SELECT typeof(pg_catalog.pg_get_expr(note, 1)) FROM sensors LIMIT 1" \
  xq_four "SELECT x FROM long_sequence(4)" \
  xq_one "SELECT x FROM long_sequence(1)" \
  xq_zero "SELECT x FROM long_sequence(0)" \
  xq_neg "SELECT x FROM long_sequence(-1)" \
  xq_null "SELECT x FROM long_sequence(null)" \
  xq_case "SELECT x FROM LONG_SEQUENCE(2)" \
  xq_str "SELECT x FROM long_sequence('2')" \
  xq_where "SELECT x FROM long_sequence(4) WHERE x > 2" \
  xq_none "SELECT x FROM long_sequence(4) WHERE x > 100" \
  xq_lim1 "SELECT x FROM long_sequence(4) LIMIT 1" \
  xq_lim2 "SELECT x FROM long_sequence(4) LIMIT 2" \
  xq_lim0 "SELECT x FROM long_sequence(4) LIMIT 0" \
  xq_type "SELECT typeof(x) FROM long_sequence(1)" \
  gs_four "SELECT * FROM generate_series(1, 4)" \
  gs_one "SELECT * FROM generate_series(1, 1)" \
  gs_swap "SELECT * FROM generate_series(4, 1)" \
  gs_step "SELECT * FROM generate_series(1, 4, 2)" \
  gs_down "SELECT * FROM generate_series(1, 3, -1)" \
  gs_zero "SELECT * FROM generate_series(0, 2)" \
  gs_neg "SELECT * FROM generate_series(-2, 1)" \
  gs_case "SELECT * FROM GENERATE_SERIES(1, 2)" \
  gs_str "SELECT * FROM generate_series('1', '3')" \
  gs_dbl "SELECT * FROM generate_series(1.5, 3)" \
  gs_where "SELECT * FROM generate_series(1, 4) WHERE generate_series > 2" \
  gs_lim1 "SELECT * FROM generate_series(1, 4) LIMIT 1" \
  gs_lim0 "SELECT * FROM generate_series(1, 4) LIMIT 0" \
  gs_type "SELECT typeof(generate_series) FROM generate_series(1, 1)" \
  yt_sec "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:02.000000Z', '1s')" \
  yt_day "SELECT * FROM generate_series('2020-01-01', '2020-01-03', '1d')" \
  yt_same "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.000000Z', '1s')" \
  yt_rev "SELECT * FROM generate_series('2020-01-01T00:00:02.000000Z', '2020-01-01T00:00:00.000000Z', '1s')" \
  yt_lim0 "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:02.000000Z', '2s') LIMIT 0" \
  yt_type "SELECT typeof(generate_series) FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.000000Z', '1s')" \
  yk_hour "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T02:00:00.000000Z', '1h')" \
  yk_min "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:02:00.000000Z', '1m')" \
  yk_week "SELECT * FROM generate_series('2020-01-01', '2020-01-15', '1w')" \
  yu_mon "SELECT * FROM generate_series('2020-01-31', '2020-04-30', '1M')" \
  yu_short "SELECT * FROM generate_series('2020-01-31', '2020-03-31', '1M')" \
  yu_year "SELECT * FROM generate_series('2020-01-01', '2022-01-01', '1y')" \
  yu_milli "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.002000Z', '1T')" \
  yu_micro "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.000002Z', '1U')" \
  yv_hour "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T02:00:00.000000Z', '1H')" \
  yv_nano "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.000003Z', '1000n')" \
  yv_type "SELECT typeof(generate_series) FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.000003Z', '1000n')" \
  jn_id "SELECT a.id, b.id FROM sensors a JOIN sensors b ON a.id = b.id" \
  jn_inner "SELECT a.id, b.id FROM sensors a INNER JOIN sensors b ON a.id = b.id" \
  jn_where "SELECT a.id, b.note FROM sensors a JOIN sensors b ON a.id = b.id WHERE a.id = 1" \
  jl_loc "SELECT a.location, b.id FROM sensors a JOIN sensors b ON a.location = b.location" \
  jd_loc "SELECT a.id, b.id FROM sensors a JOIN days b ON a.location = b.location" \
  jd_id "SELECT a.id, b.id FROM sensors a JOIN days b ON a.id = b.id" \
  jd_note "SELECT a.id, b.note FROM sensors a JOIN days b ON a.id = b.id" \
  lf_id "SELECT a.id, b.id FROM sensors a LEFT JOIN days b ON a.id = b.id" \
  lf_note "SELECT a.id, b.note FROM sensors a LEFT JOIN days b ON a.id = b.id" \
  lf_self "SELECT a.id, b.id FROM sensors a LEFT JOIN sensors b ON a.id = b.id" \
  rj_id "SELECT a.id, b.id FROM sensors a RIGHT JOIN days b ON a.id = b.id" \
  rj_note "SELECT a.id, b.note FROM sensors a RIGHT JOIN days b ON a.id = b.id" \
  fj_id "SELECT a.id, b.id FROM sensors a FULL JOIN days b ON a.id = b.id" \
  fj_note "SELECT a.id, b.note FROM sensors a FULL JOIN days b ON a.id = b.id" \
  cj_id "SELECT a.id, b.id FROM sensors a CROSS JOIN days b" \
  jj_id "SELECT a.id, b.id, c.id FROM sensors a JOIN days b ON a.id = b.id JOIN sensors c ON a.id = c.id" \
  jj_note "SELECT a.id, b.note, c.id FROM sensors a JOIN days b ON a.id = b.id JOIN sensors c ON a.id = c.id" \
  oj_id "SELECT a.id, b.id FROM sensors a JOIN days b ON a.id = b.id ORDER BY a.id" \
  oj_note "SELECT a.id, b.note FROM sensors a JOIN days b ON a.id = b.id ORDER BY b.note" \
  az_join "SELECT a.id, b.id FROM sensors AS a JOIN days AS b ON a.id = b.id" \
  az_where "SELECT s.id FROM sensors AS s WHERE s.id = 1" \
  az_order "SELECT id FROM sensors AS s ORDER BY s.id" \
  gy_loc "SELECT location, count() FROM sensors AS s GROUP BY s.location ORDER BY location" \
  gy_qual "SELECT s.location, count() FROM sensors AS s GROUP BY s.location ORDER BY s.location" \
  qn_note "SELECT length(s.note) FROM sensors AS s" \
  lw_note "SELECT lower(s.note) FROM sensors AS s" \
  up_loc "SELECT upper(s.location) FROM sensors AS s" \
  cq_note "SELECT concat(s.note, s.location) FROM sensors AS s" \
  lx_note "SELECT left(s.note, 1) FROM sensors AS s" \
  sv_note "SELECT substring(s.note, 1, 1) FROM sensors AS s"

matrix_args=()
for pair_fields in \
  "byte_int|b|flags" \
  "byte_long|b|id" \
  "byte_float|b|score" \
  "byte_double|b|reading" \
  "short_int|code|flags" \
  "short_long|code|id" \
  "short_float|code|score" \
  "short_double|code|reading" \
  "int_float|flags|score" \
  "int_double|flags|reading" \
  "long_double|id|reading"; do
  IFS='|' read -r pair left right <<<"$pair_fields"
  for op_fields in "add|+|> 0" "sub|-|> 0" "mul|*|< 0" "div|/|> 0" "mod|%|!= 0"; do
    IFS='|' read -r name operator condition <<<"$op_fields"
    lhs="$left"
    rhs="$right"
    if [[ ( "$pair" == "byte_long" || "$pair" == "short_float" || "$pair" == "int_double" ) \
      && ( "$name" == "sub" || "$name" == "div" || "$name" == "mod" ) ]]; then
      lhs="$right"
      rhs="$left"
    fi
    matrix_args+=("where_expr_matrix_${pair}_${name}" "SELECT id FROM sensors WHERE ${lhs} ${operator} ${rhs} ${condition} ORDER BY ts")
  done
done
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${matrix_args[@]}"

reverse_matrix_args=()
for pair_fields in \
  "byte_short|b|code" \
  "byte_int|b|flags" \
  "byte_float|b|score" \
  "byte_double|b|reading" \
  "short_int|code|flags" \
  "short_long|code|id" \
  "short_double|code|reading" \
  "int_long|flags|id" \
  "int_float|flags|score" \
  "long_float|id|score" \
  "long_double|id|reading" \
  "float_double|score|reading"; do
  IFS='|' read -r pair left right <<<"$pair_fields"
  for op_fields in "sub|-|> 0" "div|/|> 0" "mod|%|!= 0"; do
    IFS='|' read -r name operator condition <<<"$op_fields"
    reverse_matrix_args+=("where_expr_matrix_reverse_${pair}_${name}" "SELECT id FROM sensors WHERE ${right} ${operator} ${left} ${condition} ORDER BY ts")
  done
done
reverse_matrix_args+=(
  "where_expr_matrix_sentinel_byte_short_pair" "SELECT id FROM sensors WHERE b + code - code - 2147483647 - 1 - b = NULL ORDER BY ts"
  "where_expr_matrix_sentinel_byte_int_pair" "SELECT id FROM sensors WHERE b + flags - flags - 2147483647 - 1 - b = NULL ORDER BY ts"
  "where_expr_matrix_sentinel_short_int_pair" "SELECT id FROM sensors WHERE code + flags - flags - 2147483647 - 1 - code = NULL ORDER BY ts"
  "where_expr_matrix_sentinel_byte_long_pair" "SELECT id FROM sensors WHERE id + b - b - 9223372036854775807 - 1 - id = NULL ORDER BY ts"
  "where_expr_matrix_sentinel_short_long_pair" "SELECT id FROM sensors WHERE id + code - code - 9223372036854775807 - 1 - id = NULL ORDER BY ts"
  "where_expr_matrix_sentinel_int_long_pair" "SELECT id FROM sensors WHERE id + flags - flags - 9223372036854775807 - 1 - id = NULL ORDER BY ts"
  "where_expr_matrix_sentinel_byte_int_min" "SELECT id FROM sensors WHERE b - 2147483647 - 1 - b = NULL ORDER BY ts"
  "where_expr_matrix_sentinel_short_int_min" "SELECT id FROM sensors WHERE code - 2147483647 - 1 - code = NULL ORDER BY ts"
  "where_expr_matrix_sentinel_int_min" "SELECT id FROM sensors WHERE flags - 2147483647 - 1 - flags = NULL ORDER BY ts"
  "where_expr_matrix_sentinel_long_int_min" "SELECT id FROM sensors WHERE id + flags - flags - 9223372036854775807 - 1 - id = NULL ORDER BY ts"
)
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${reverse_matrix_args[@]}"

same_type_args=()
for pair_fields in \
  "byte|b" \
  "short|code" \
  "int|flags" \
  "long|id" \
  "float|score" \
  "double|reading"; do
  IFS='|' read -r name column <<<"$pair_fields"
  for op_fields in "add|+|> 0" "sub|-|= 0" "mul|*|> 0" "div|/|= 1" "mod|%|= 0"; do
    IFS='|' read -r operator_name operator condition <<<"$op_fields"
    same_type_args+=("where_expr_overflow_matrix_${name}_same_${operator_name}" "SELECT id FROM sensors WHERE ${column} ${operator} ${column} ${condition} ORDER BY ts")
  done
done
same_type_args+=(
  "where_expr_overflow_matrix_int_add_min" "SELECT id FROM sensors WHERE cast(id AS INT) + 2147483646 = NULL ORDER BY ts"
  "where_expr_overflow_matrix_int_add_min_reverse" "SELECT id FROM sensors WHERE 2147483646 + cast(id AS INT) = NULL ORDER BY ts"
  "where_expr_overflow_matrix_int_mul_min" "SELECT id FROM sensors WHERE cast(id AS INT) * 1073741824 = NULL ORDER BY ts"
  "where_expr_overflow_matrix_int_mul_min_reverse" "SELECT id FROM sensors WHERE 1073741824 * cast(id AS INT) = NULL ORDER BY ts"
  "where_expr_overflow_matrix_long_add_min" "SELECT id FROM sensors WHERE id + 9223372036854775807 + 1 = NULL ORDER BY ts"
  "where_expr_overflow_matrix_long_add_min_reverse" "SELECT id FROM sensors WHERE 9223372036854775807 + id + 1 = NULL ORDER BY ts"
  "where_expr_overflow_matrix_long_mul_min" "SELECT id FROM sensors WHERE id * 9223372036854775807 + id = NULL ORDER BY ts"
  "where_expr_overflow_matrix_long_mul_min_reverse" "SELECT id FROM sensors WHERE 9223372036854775807 * id + id = NULL ORDER BY ts"
)
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${same_type_args[@]}"

type_args=()
type_names=(byte short int long float double)
type_columns=(b code flags id score reading)
type_operators=("add|+" "sub|-" "mul|*" "div|/" "mod|%")
for ((left_index = 0; left_index < ${#type_names[@]}; left_index++)); do
  left_name="${type_names[$left_index]}"
  left_column="${type_columns[$left_index]}"
  for op_fields in "${type_operators[@]}"; do
    IFS='|' read -r operator_name operator <<<"$op_fields"
    type_args+=("where_expr_arithmetic_type_same_${left_name}_${operator_name}" "SELECT typeof(${left_column} ${operator} ${left_column}) FROM sensors LIMIT 1")
  done
  for ((right_index = left_index + 1; right_index < ${#type_names[@]}; right_index++)); do
    right_name="${type_names[$right_index]}"
    right_column="${type_columns[$right_index]}"
    pair="${left_name}_${right_name}"
    for op_fields in "${type_operators[@]}"; do
      IFS='|' read -r operator_name operator <<<"$op_fields"
      type_args+=("where_expr_arithmetic_type_${pair}_${operator_name}_forward" "SELECT typeof(${left_column} ${operator} ${right_column}) FROM sensors LIMIT 1")
      type_args+=("where_expr_arithmetic_type_${pair}_${operator_name}_reverse" "SELECT typeof(${right_column} ${operator} ${left_column}) FROM sensors LIMIT 1")
    done
  done
done
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${type_args[@]}"

temporal_type_args=()
temporal_names=(date timestamp)
temporal_columns=(day ts)
numeric_names=(byte short int long float double)
numeric_columns=(b code flags id score reading)
for ((left_index = 0; left_index < ${#temporal_names[@]}; left_index++)); do
  temporal_name="${temporal_names[$left_index]}"
  temporal_column="${temporal_columns[$left_index]}"
  for op_fields in "${type_operators[@]}"; do
    IFS='|' read -r operator_name operator <<<"$op_fields"
    temporal_type_args+=("where_expr_arithmetic_temporal_type_same_${temporal_name}_${operator_name}" "SELECT typeof(${temporal_column} ${operator} ${temporal_column}) FROM sensors LIMIT 1")
  done
  for ((right_index = left_index + 1; right_index < ${#temporal_names[@]}; right_index++)); do
    right_name="${temporal_names[$right_index]}"
    right_column="${temporal_columns[$right_index]}"
    pair="${temporal_name}_${right_name}"
    for op_fields in "${type_operators[@]}"; do
      IFS='|' read -r operator_name operator <<<"$op_fields"
      temporal_type_args+=("where_expr_arithmetic_temporal_type_${pair}_${operator_name}_forward" "SELECT typeof(${temporal_column} ${operator} ${right_column}) FROM sensors LIMIT 1")
      temporal_type_args+=("where_expr_arithmetic_temporal_type_${pair}_${operator_name}_reverse" "SELECT typeof(${right_column} ${operator} ${temporal_column}) FROM sensors LIMIT 1")
    done
  done
  for ((right_index = 0; right_index < ${#numeric_names[@]}; right_index++)); do
    right_name="${numeric_names[$right_index]}"
    right_column="${numeric_columns[$right_index]}"
    pair="${temporal_name}_${right_name}"
    for op_fields in "${type_operators[@]}"; do
      IFS='|' read -r operator_name operator <<<"$op_fields"
      temporal_type_args+=("where_expr_arithmetic_temporal_type_${pair}_${operator_name}_forward" "SELECT typeof(${temporal_column} ${operator} ${right_column}) FROM sensors LIMIT 1")
      temporal_type_args+=("where_expr_arithmetic_temporal_type_${pair}_${operator_name}_reverse" "SELECT typeof(${right_column} ${operator} ${temporal_column}) FROM sensors LIMIT 1")
    done
  done
done
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${temporal_type_args[@]}"

temporal_value_args=()
while IFS=$'\t' read -r name sql; do
  temporal_value_args+=("$name" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/where_expr_arithmetic_temporal_value_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${temporal_value_args[@]}"

select_arithmetic_args=()
while IFS=$'\t' read -r name sql; do
  select_arithmetic_args+=("sel_arith_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/select_expr_arithmetic_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${select_arithmetic_args[@]}"

select_arithmetic_matrix_args=()
while IFS=$'\t' read -r name sql; do
  select_arithmetic_matrix_args+=("$name" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/select_expr_arithmetic_matrix_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${select_arithmetic_matrix_args[@]}"

select_arithmetic_edge_args=()
while IFS=$'\t' read -r name sql; do
  select_arithmetic_edge_args+=("sel_arith_edge_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/select_expr_arithmetic_edge_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${select_arithmetic_edge_args[@]}"

compare_captured_numeric \
  "$ROOT_DIR/tests/fixtures/h1" \
  "$ROOT_DIR/tests/fixtures/h1/select_expr_arithmetic_temporal_matrix_queries.tsv" \
  "$ROOT_DIR/tests/fixtures/h1/select_expr_arithmetic_temporal_matrix_oracle.jsonl"

group_by_arithmetic_args=()
while IFS=$'\t' read -r name sql; do
  group_by_arithmetic_args+=("group_arith_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/group_by_arithmetic_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${group_by_arithmetic_args[@]}"

group_by_multi_args=()
while IFS=$'\t' read -r name sql; do
  group_by_multi_args+=("group_multi_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/group_by_multi_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${group_by_multi_args[@]}"

group_by_multi_aggregate_args=()
while IFS=$'\t' read -r name sql; do
  group_by_multi_aggregate_args+=("group_multi_agg_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/group_by_multi_aggregate_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${group_by_multi_aggregate_args[@]}"

group_by_multi_special_args=()
while IFS=$'\t' read -r name sql; do
  group_by_multi_special_args+=("group_multi_special_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/group_by_multi_special_aggregates_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${group_by_multi_special_args[@]}"

group_by_multi_weighted_args=()
while IFS=$'\t' read -r name sql; do
  group_by_multi_weighted_args+=("group_multi_weighted_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/group_by_multi_weighted_aggregates_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${group_by_multi_weighted_args[@]}"

group_by_keys_only_args=()
while IFS=$'\t' read -r name sql; do
  group_by_keys_only_args+=("group_keys_only_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/group_by_keys_only_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${group_by_keys_only_args[@]}"

group_by_scalar_keys_args=()
while IFS=$'\t' read -r name sql; do
  group_by_scalar_keys_args+=("group_keys_scalar_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/group_by_keys_scalar_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${group_by_scalar_keys_args[@]}"

group_by_function_keys_args=()
while IFS=$'\t' read -r name sql; do
  group_by_function_keys_args+=("group_keys_fn_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/group_by_keys_function_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${group_by_function_keys_args[@]}"

not_projection_args=()
while IFS=$'\t' read -r name sql; do
  not_projection_args+=("not_projection_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/not_projection_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${not_projection_args[@]}"

not_projection_nested_args=()
while IFS=$'\t' read -r name sql; do
  not_projection_nested_args+=("not_projection_nested_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/not_projection_nested_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${not_projection_nested_args[@]}"

not_projection_boolean_args=()
while IFS=$'\t' read -r name sql; do
  not_projection_boolean_args+=("not_projection_boolean_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/not_projection_boolean_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${not_projection_boolean_args[@]}"

boolean_projection_args=()
while IFS=$'\t' read -r name sql; do
  boolean_projection_args+=("boolean_projection_${name}" "$sql")
done < "$ROOT_DIR/tests/fixtures/h1/boolean_projection_queries.tsv"
compare_captured "$ROOT_DIR/tests/fixtures/h1" "${boolean_projection_args[@]}"

compare_captured "$ROOT_DIR/tests/fixtures/h2" \
  select_star "SELECT * FROM days ORDER BY ts" \
  nb_temporal_days "SELECT id FROM days WHERE ts NOT BETWEEN '2020-01-02T00:00:00Z' AND '2020-01-03T00:00:00Z' ORDER BY ts" \
  madrid "SELECT id, note FROM days WHERE location = 'madrid' ORDER BY ts" \
  id_null "SELECT id FROM days WHERE id = NULL" \
  notes "SELECT note FROM days ORDER BY ts" \
  limit_ts "SELECT id FROM days ORDER BY ts LIMIT 2" \
  limit_madrid "SELECT id, note FROM days WHERE location = 'madrid' ORDER BY ts LIMIT 1" \
  limit_notes "SELECT note FROM days ORDER BY ts LIMIT 3" \
  limit_neg "SELECT id FROM days ORDER BY ts LIMIT -2" \
  limit_range "SELECT id FROM days ORDER BY ts LIMIT 1, 3" \
  limit_ts "SELECT id FROM days ORDER BY ts LIMIT -4, -2" \
  limit_madrid "SELECT id, note FROM days WHERE location = 'madrid' ORDER BY ts LIMIT 0, 1" \
  desc_ts "SELECT id FROM days ORDER BY ts DESC" \
  desc_madrid "SELECT id, note FROM days WHERE location = 'madrid' ORDER BY ts DESC" \
  desc_id "SELECT id FROM days ORDER BY id DESC" \
  desc_note "SELECT note FROM days ORDER BY note DESC" \
  order_location_ts_desc "SELECT id FROM days ORDER BY location, ts DESC" \
  order_location_desc_id "SELECT id FROM days ORDER BY location DESC, id" \
  order_madrid_note "SELECT id, note FROM days WHERE location = 'madrid' ORDER BY note DESC, id" \
  count_all "SELECT count() FROM days" \
  count_id "SELECT count(id) FROM days" \
  count_note "SELECT count(note) FROM days" \
  count_madrid "SELECT count(location) FROM days WHERE location = 'madrid'" \
  group_id "SELECT id, count() FROM days GROUP BY id ORDER BY id" \
  group_location "SELECT location, count() FROM days GROUP BY location ORDER BY location" \
  group_madrid "SELECT location, count(id) FROM days WHERE location = 'madrid' GROUP BY location" \
  group_null_id "SELECT id, count() FROM days WHERE id = NULL GROUP BY id" \
  min_id "SELECT min(id) FROM days" \
  min_note "SELECT min(note) FROM days" \
  max_note "SELECT max(note) FROM days" \
  min_null "SELECT min(id) FROM days WHERE id = NULL" \
  group_min_id "SELECT location, min(id) FROM days GROUP BY location ORDER BY location" \
  group_max_note "SELECT location, max(note) FROM days GROUP BY location ORDER BY location" \
  sum_id "SELECT sum(id) FROM days" \
  sum_ts "SELECT sum(ts) FROM days" \
  sum_location "SELECT sum(location) FROM days" \
  sum_null "SELECT sum(id) FROM days WHERE id = NULL" \
  group_sum_id "SELECT location, sum(id) FROM days GROUP BY location ORDER BY location" \
  avg_id "SELECT avg(id) FROM days" \
  avg_null "SELECT avg(id) FROM days WHERE id = NULL" \
  avg_ts "SELECT avg(ts) FROM days" \
  group_avg_id "SELECT location, avg(id) FROM days GROUP BY location ORDER BY location" \
  group_avg_by_value "SELECT location, avg(id) FROM days GROUP BY location ORDER BY avg(id)" \
  first_id "SELECT first(id) FROM days" \
  last_id "SELECT last(id) FROM days" \
  first_note "SELECT first(note) FROM days" \
  last_note "SELECT last(note) FROM days" \
  first_ts "SELECT first(ts) FROM days" \
  last_ts "SELECT last(ts) FROM days" \
  first_null "SELECT first(id) FROM days WHERE id = NULL" \
  group_first_id "SELECT location, first(id) FROM days GROUP BY location ORDER BY location" \
  group_last_id "SELECT location, last(id) FROM days GROUP BY location ORDER BY location" \
  group_last_note "SELECT location, last(note) FROM days GROUP BY location ORDER BY last(note)" \
  cd_id "SELECT count_distinct(id) FROM days" \
  cd_note "SELECT count_distinct(note) FROM days" \
  cd_location "SELECT count_distinct(location) FROM days" \
  cd_null "SELECT count_distinct(id) FROM days WHERE id = NULL" \
  group_cd_id "SELECT location, count_distinct(id) FROM days GROUP BY location ORDER BY location" \
  group_cd_by_value "SELECT location, count_distinct(note) FROM days GROUP BY location ORDER BY count_distinct(note)" \
  concat_note_location "SELECT concat(note, location) FROM days" \
  concat_order_ts "SELECT concat(location, note) FROM days ORDER BY ts" \
  length_note "SELECT length(note) FROM days" \
  length_location "SELECT length(location) FROM days ORDER BY ts" \
  lower_note "SELECT lower(note) FROM days" \
  lower_location "SELECT lower(location) FROM days ORDER BY ts" \
  upper_note "SELECT upper(note) FROM days" \
  upper_location "SELECT upper(location) FROM days ORDER BY ts" \
  left_note "SELECT left(note, 2) FROM days" \
  right_note "SELECT right(note, 2) FROM days" \
  left_location "SELECT left(location, 3) FROM days ORDER BY ts" \
  sub_note "SELECT substring(note, 2, 4) FROM days" \
  sub_neg "SELECT substring(note, -1, 4) FROM days" \
  sub_location "SELECT substring(location, 2, 3) FROM days ORDER BY ts" \
  trim_note "SELECT trim(note) FROM days" \
  trim_location "SELECT trim(location) FROM days ORDER BY ts" \
  ltrim_note "SELECT ltrim(note) FROM days" \
  rtrim_location "SELECT rtrim(location) FROM days ORDER BY ts" \
  rep_note "SELECT replace(note, 'a', 'X') FROM days" \
  rep_location "SELECT replace(location, 'a', 'A') FROM days ORDER BY ts" \
  sw_note "SELECT starts_with(note, 'al') FROM days" \
  sw_location "SELECT starts_with(location, 'mad') FROM days ORDER BY ts" \
  sp_note "SELECT strpos(note, 'a') FROM days" \
  sp_location "SELECT strpos(location, 'id') FROM days ORDER BY ts" \
  part_note "SELECT split_part(note, 'a', 1) FROM days" \
  part_location "SELECT split_part(location, 'a', 2) FROM days ORDER BY ts" \
  tl_note "SELECT to_lowercase(note) FROM days" \
  tu_note "SELECT to_uppercase(note) FROM days ORDER BY ts" \
  tl_location "SELECT to_lowercase(location) FROM days ORDER BY ts" \
  rp_location "SELECT rpad(location, 8, '.') FROM days ORDER BY ts" \
  qi_location "SELECT quote_ident(location) FROM days ORDER BY ts" \
  qi_note "SELECT quote_ident(note) FROM days" \
  lb_note "SELECT length_bytes(note) FROM days" \
  sz_id "SELECT size_pretty(id) FROM days ORDER BY ts" \
  abs_id "SELECT abs(id) FROM days ORDER BY ts" \
  rd_id "SELECT round(id) FROM days ORDER BY ts" \
  fl_id "SELECT floor(id) FROM days ORDER BY ts" \
  ce_id "SELECT ceil(id) FROM days ORDER BY ts" \
  sg_id "SELECT sign(id) FROM days ORDER BY ts" \
  sq_id "SELECT sqrt(id) FROM days ORDER BY ts" \
  pw_id "SELECT power(id, 2) FROM days ORDER BY ts" \
  ln_id "SELECT ln(id) FROM days ORDER BY ts" \
  lg_id "SELECT log(id) FROM days ORDER BY ts" \
  ex_id "SELECT exp(id) FROM days ORDER BY ts" \
  pi_id "SELECT pi() FROM days ORDER BY ts" \
  gt_id "SELECT greatest(id, 2) FROM days ORDER BY ts" \
  ls_id "SELECT least(id, 2) FROM days ORDER BY ts" \
  rdn_id "SELECT round_down(id, 0) FROM days ORDER BY ts" \
  rup_id "SELECT round_up(id, 0) FROM days ORDER BY ts" \
  rhe_id "SELECT round_half_even(id, 0) FROM days ORDER BY ts" \
  ca_note "SELECT coalesce(note, 'x') FROM days ORDER BY ts" \
  ca_id "SELECT coalesce(id, 0) FROM days ORDER BY ts" \
  ni_note "SELECT nullif(note, 'x') FROM days ORDER BY ts" \
  ni_id "SELECT nullif(id, 2) FROM days ORDER BY ts" \
  cs_id_int "SELECT cast(id AS INT) FROM days ORDER BY ts" \
  cs_note "SELECT cast(note AS STRING) FROM days ORDER BY ts" \
  da_day "SELECT dateadd('d', 1, ts) FROM days ORDER BY ts" \
  df_day "SELECT datediff('d', ts, '2020-01-05T00:00:00.000000Z') FROM days ORDER BY ts" \
  yr_ts "SELECT year(ts) FROM days ORDER BY ts" \
  mo_ts "SELECT month(ts) FROM days ORDER BY ts" \
  dy_ts "SELECT day(ts) FROM days ORDER BY ts" \
  hr_ts "SELECT hour(ts) FROM days ORDER BY ts" \
  mi_ts "SELECT minute(ts) FROM days ORDER BY ts" \
  se_ts "SELECT second(ts) FROM days ORDER BY ts" \
  ms_ts "SELECT millis(ts) FROM days ORDER BY ts" \
  mc_ts "SELECT micros(ts) FROM days ORDER BY ts" \
  dw_ts "SELECT day_of_week(ts) FROM days ORDER BY ts" \
  wy_ts "SELECT week_of_year(ts) FROM days ORDER BY ts" \
  dt_hour "SELECT date_trunc('hour', ts) FROM days ORDER BY ts" \
  tf_hour "SELECT timestamp_floor('h', ts) FROM days ORDER BY ts" \
  tc_hour "SELECT timestamp_ceil('h', ts) FROM days ORDER BY ts" \
  ly_days "SELECT is_leap_year(ts) FROM days ORDER BY ts" \
  dm_days "SELECT days_in_month(ts) FROM days ORDER BY ts" \
  ts_days "SELECT to_str(ts, 'yyyy-MM-dd') FROM days ORDER BY ts" \
  em_days "SELECT is_end_of_month(ts) FROM days ORDER BY ts" \
  ds_days "SELECT day_of_week_sunday_first(ts) FROM days ORDER BY ts" \
  tt_days "SELECT to_timestamp(note) FROM days ORDER BY ts" \
  tp_days "SELECT to_timestamp(note, 'yyyy-MM-dd') FROM days ORDER BY ts" \
  xt_days "SELECT extract(day FROM ts) FROM days ORDER BY ts" \
  td_days "SELECT to_date(note, 'yyyy-MM-dd') FROM days ORDER BY ts" \
  m5_days "SELECT md5(note) FROM days ORDER BY ts" \
  s1_days "SELECT sha1(note) FROM days ORDER BY ts" \
  s2_days "SELECT sha256(note) FROM days ORDER BY ts" \
  sn_days "SELECT sin(id) FROM days ORDER BY ts" \
  sn_days_ts "SELECT sin(ts) FROM days ORDER BY ts" \
  co_days "SELECT cos(id) FROM days ORDER BY ts" \
  tn_days "SELECT tan(id) FROM days ORDER BY ts" \
  tn_days_ts "SELECT tan(ts) FROM days ORDER BY ts" \
  an_days "SELECT asin(id) FROM days ORDER BY ts" \
  ac_days "SELECT acos(id) FROM days ORDER BY ts" \
  at_days "SELECT atan(id) FROM days ORDER BY ts" \
  a2_days "SELECT atan2(id, 1) FROM days ORDER BY ts" \
  dg_days "SELECT degrees(id) FROM days ORDER BY ts" \
  ra_days "SELECT radians(id) FROM days ORDER BY ts" \
  ct_days "SELECT cot(id) FROM days ORDER BY ts" \
  ct_days_ts "SELECT cot(ts) FROM days ORDER BY ts" \
  ty_days "SELECT typeof(id) FROM days ORDER BY ts" \
  ty_days_note "SELECT typeof(note) FROM days ORDER BY ts" \
  ty_days_loc "SELECT typeof(location) FROM days ORDER BY ts" \
  nt_days "SELECT not(null) FROM days ORDER BY ts" \
  sd_days "SELECT stddev(id) FROM days" \
  sd_days_grp "SELECT stddev(id) FROM days GROUP BY location ORDER BY location" \
  vr_days "SELECT variance(id) FROM days" \
  vr_days_grp "SELECT variance(id) FROM days GROUP BY location ORDER BY location" \
  vp_days "SELECT var_pop(id) FROM days" \
  vp_days_grp "SELECT var_pop(id) FROM days GROUP BY location ORDER BY location" \
  dp_days "SELECT stddev_pop(id) FROM days" \
  dp_days_grp "SELECT stddev_pop(id) FROM days GROUP BY location ORDER BY location" \
  ks_days "SELECT ksum(id) FROM days" \
  ks_days_grp "SELECT ksum(id) FROM days GROUP BY location ORDER BY location" \
  ns_days "SELECT nsum(id) FROM days" \
  ns_days_grp "SELECT nsum(id) FROM days GROUP BY location ORDER BY location" \
  ap_days "SELECT approx_count_distinct(id) FROM days" \
  ap_days_grp "SELECT approx_count_distinct(id) FROM days GROUP BY location ORDER BY location" \
  ap_days_loc "SELECT approx_count_distinct(location) FROM days" \
  ap_days_ts "SELECT approx_count_distinct(ts) FROM days" \
  sa_days "SELECT string_agg(note, ',') FROM days" \
  sa_days_grp "SELECT string_agg(note, ',') FROM days GROUP BY location ORDER BY location" \
  cr_days "SELECT corr(id, ts) FROM days" \
  cr_days_grp "SELECT corr(id, ts) FROM days GROUP BY location ORDER BY location" \
  ri_days "SELECT regr_intercept(id, ts) FROM days" \
  ri_days_grp "SELECT regr_intercept(id, ts) FROM days GROUP BY location ORDER BY location" \
  r2_days "SELECT regr_r2(id, ts) FROM days" \
  r2_days_grp "SELECT regr_r2(id, ts) FROM days GROUP BY location ORDER BY location" \
  ss_days "SELECT stddev_samp(id) FROM days" \
  vs_days "SELECT var_samp(id) FROM days" \
  fn_days "SELECT first_not_null(id) FROM days" \
  fn_days_note "SELECT first_not_null(note) FROM days" \
  fn_days_grp "SELECT first_not_null(note) FROM days GROUP BY location ORDER BY location" \
  lz_days "SELECT last_not_null(id) FROM days" \
  lz_days_note "SELECT last_not_null(note) FROM days" \
  lz_days_grp "SELECT last_not_null(note) FROM days GROUP BY location ORDER BY location" \
  bw_days "SELECT bit_and(id) FROM days" \
  bw_days_grp "SELECT bit_and(id) FROM days GROUP BY location ORDER BY location" \
  br_days "SELECT bit_or(id) FROM days" \
  br_days_grp "SELECT bit_or(id) FROM days GROUP BY location ORDER BY location" \
  bx_days "SELECT bit_xor(id) FROM days" \
  bx_days_grp "SELECT bit_xor(id) FROM days GROUP BY location ORDER BY location" \
  gm_days "SELECT geomean(id) FROM days" \
  gm_days_grp "SELECT geomean(id) FROM days GROUP BY location ORDER BY location" \
  sk_days "SELECT skewness(id) FROM days" \
  sk_days_grp "SELECT skewness(id) FROM days GROUP BY location ORDER BY location" \
  me_days_loc "SELECT mode(location) FROM days" \
  me_days_id "SELECT mode(id) FROM days" \
  me_days_grp "SELECT mode(id) FROM days GROUP BY location ORDER BY location" \
  me_days_loc_grp "SELECT mode(location) FROM days GROUP BY location ORDER BY location" \
  am_days "SELECT approx_median(id) FROM days" \
  am_days_grp "SELECT approx_median(id) FROM days GROUP BY location ORDER BY location" \
  pc_days "SELECT approx_percentile(id, 0.5) FROM days" \
  pc_days0 "SELECT approx_percentile(id, 0) FROM days" \
  pc_days1 "SELECT approx_percentile(id, 1) FROM days" \
  pc_days_grp "SELECT approx_percentile(id, 0.5) FROM days GROUP BY location ORDER BY location" \
  ax_days "SELECT arg_max(note, id) FROM days" \
  ax_days_loc "SELECT arg_max(location, id) FROM days" \
  ax_days_grp "SELECT arg_max(note, id) FROM days GROUP BY location ORDER BY location" \
  ax_days_ts "SELECT arg_max(ts, id) FROM days" \
  im_days "SELECT arg_min(id, id) FROM days" \
  im_days_loc "SELECT arg_min(location, id) FROM days" \
  im_days_grp "SELECT arg_min(id, id) FROM days GROUP BY location ORDER BY location" \
  im_days_ts "SELECT arg_min(ts, id) FROM days" \
  ud_days "SELECT string_distinct_agg(note, ',') FROM days" \
  ud_days_loc "SELECT string_distinct_agg(location, ',') FROM days" \
  ud_days_grp "SELECT string_distinct_agg(note, ',') FROM days GROUP BY location ORDER BY location" \
  ud_days_id "SELECT string_distinct_agg(location, ',') FROM days GROUP BY id ORDER BY id" \
  kp_days "SELECT kurtosis_pop(id) FROM days" \
  kp_days_grp "SELECT kurtosis_pop(id) FROM days GROUP BY location ORDER BY location" \
  wp_days "SELECT skewness_pop(id) FROM days" \
  wp_days_grp "SELECT skewness_pop(id) FROM days GROUP BY location ORDER BY location" \
  vw_days "SELECT vwap(id, id) FROM days" \
  vw_days_grp "SELECT vwap(id, id) FROM days GROUP BY location ORDER BY location" \
  tw_days "SELECT twap(id, ts) FROM days" \
  tw_days_grp "SELECT twap(id, ts) FROM days GROUP BY location ORDER BY location" \
  sl_days "SELECT sparkline(id) FROM days" \
  sl_days_grp "SELECT sparkline(id) FROM days GROUP BY location ORDER BY location" \
  wa_days "SELECT weighted_avg(id, id) FROM days" \
  wa_days_grp "SELECT weighted_avg(id, id) FROM days GROUP BY location ORDER BY location" \
  wd_days "SELECT weighted_stddev(id, id) FROM days" \
  wd_days_grp "SELECT weighted_stddev(id, id) FROM days GROUP BY location ORDER BY location" \
  wf_days "SELECT weighted_stddev_freq(id, id) FROM days" \
  wf_days_grp "SELECT weighted_stddev_freq(id, id) FROM days GROUP BY location ORDER BY location" \
  wr_days "SELECT weighted_stddev_rel(id, id) FROM days" \
  wr_days_grp "SELECT weighted_stddev_rel(id, id) FROM days GROUP BY location ORDER BY location" \
  io_days "SELECT isOrdered(id) FROM days" \
  io_days_ts "SELECT isOrdered(ts) FROM days" \
  io_days_grp "SELECT isOrdered(id) FROM days GROUP BY location ORDER BY location" \
  pd_days "SELECT percentile_disc(id, 0.5) FROM days" \
  pd_days_grp "SELECT percentile_disc(id, 0.5) FROM days GROUP BY location ORDER BY location" \
  pn_days "SELECT percentile_cont(id, 0.5) FROM days" \
  pn_days_grp "SELECT percentile_cont(id, 0.5) FROM days GROUP BY location ORDER BY location" \
  sy_days "SELECT skewness_samp(id) FROM days" \
  sy_days_grp "SELECT skewness_samp(id) FROM days GROUP BY location ORDER BY location" \
  qc_days "SELECT quantile_cont(id, 0.5) FROM days" \
  qc_days_grp "SELECT quantile_cont(id, 0.5) FROM days GROUP BY location ORDER BY location" \
  qd_days "SELECT quantile_disc(id, 0.5) FROM days" \
  qd_days_grp "SELECT quantile_disc(id, 0.5) FROM days GROUP BY location ORDER BY location" \
  gl_days "SELECT glob(note, 'a*') FROM days" \
  gl_days_one "SELECT glob(note, 'a*') FROM days WHERE id = 1" \
  ik_days "SELECT ilike(note, 'A%') FROM days" \
  ik_days_one "SELECT ilike(note, 'A%') FROM days WHERE id = 1" \
  lk_days "SELECT like(note, 'a%') FROM days" \
  lk_days_one "SELECT like(note, 'a%') FROM days WHERE id = 1" \
  sx_days "SELECT switch(id, 1, 'one', 'other') FROM days" \
  sx_days_one "SELECT switch(id, 1, 'one', 'other') FROM days WHERE id = 1" \
  bn_days "SELECT bar(id, 0, 3, 3) FROM days" \
  bn_days_one "SELECT bar(id, 0, 3, 3) FROM days WHERE id = 1" \
  hv_days "SELECT haversine_dist_deg(id, id, ts) FROM days" \
  hv_days_one "SELECT haversine_dist_deg(id, id, ts) FROM days WHERE id = 1" \
  tq_days "SELECT timestamp_sequence(0, 1000000) FROM days" \
  tq_days_one "SELECT timestamp_sequence(0, 1000000) FROM days WHERE id = 1" \
  mp_days "SELECT mid(id, id) FROM days" \
  mp_days_one "SELECT mid(id, id) FROM days WHERE id = 1" \
  sb_days "SELECT spread(id, id) FROM days" \
  sb_days_one "SELECT spread(id, id) FROM days WHERE id = 1" \
  bp_days "SELECT spread_bps(id, id) FROM days" \
  bp_days_one "SELECT spread_bps(id, id) FROM days WHERE id = 1" \
  wm_days "SELECT wmid(id, id, id, id) FROM days" \
  wm_days_one "SELECT wmid(id, id, id, id) FROM days WHERE id = 1" \
  bt_days "SELECT between(id, 1, 2) FROM days" \
  bt_days_one "SELECT between(id, 1, 2) FROM days WHERE id = 1" \
  iq_days "SELECT id in (1, -1) FROM days" \
  iq_days_note "SELECT note in ('alpha', '') FROM days" \
  eq_days "SELECT id = 1 FROM days" \
  ne_days "SELECT id <> 1 FROM days" \
  lt_days "SELECT id < 1 FROM days" \
  gt_days "SELECT id > 1 FROM days" \
  gq_days "SELECT id >= 1 FROM days" \
  lq_days "SELECT id <= 1 FROM days" \
  ad_days "SELECT id + 1 FROM days" \
  ad_days_null "SELECT id + null FROM days" \
  mn_days "SELECT id - 1 FROM days" \
  mn_days_null "SELECT id - null FROM days" \
  mu_days "SELECT id * 2 FROM days" \
  mu_days_null "SELECT id * null FROM days" \
  dv_days "SELECT id / 2 FROM days" \
  dv_days_null "SELECT id / null FROM days" \
  rm_days "SELECT id % 2 FROM days" \
  rm_days_null "SELECT id % null FROM days" \
  ng_days "SELECT -id FROM days" \
  bc_days "SELECT ~id FROM days" \
  cc_days "SELECT id + id FROM days" \
  ms_days "SELECT id - id FROM days" \
  mx_days "SELECT id * id FROM days" \
  dx_days "SELECT id / id FROM days" \
  rx_days "SELECT id % id FROM days" \
  po_days "SELECT id || note FROM days" \
  nl_days "SELECT id IS NULL FROM days" \
  nn_days "SELECT id IS NOT NULL FROM days" \
  bi_days "SELECT id BETWEEN 1 AND 2 FROM days" \
  nb_days "SELECT id NOT BETWEEN 1 AND 2 FROM days" \
  lk_days "SELECT note LIKE 'a%' FROM days" \
  nu_days "SELECT note NOT LIKE 'a%' FROM days" \
  iu_days "SELECT note ILIKE 'A%' FROM days" \
  ny_days "SELECT note NOT ILIKE 'A%' FROM days" \
  rg_days "SELECT note ~ 'a.*' FROM days" \
  nx_days "SELECT note !~ 'a.*' FROM days" \
  bd_days "SELECT id & id FROM days" \
  vb_days "SELECT id | id FROM days" \
  vx_days "SELECT id ^ id FROM days" \
  qe_days "SELECT id = id FROM days" \
  nq_days "SELECT id <> id FROM days" \
  xl_days "SELECT id < id FROM days" \
  xg_days "SELECT id > id FROM days" \
  zq_days "SELECT id >= id FROM days" \
  yl_days "SELECT id <= id FROM days" \
  yn_days "SELECT id != id FROM days" \
  zs_days "SELECT id::string FROM days" \
  zl_days "SELECT id::long FROM days" \
  zi_days "SELECT id::int FROM days" \
  zd_days "SELECT id::double FROM days" \
  zf_days "SELECT id::float FROM days" \
  zb_days "SELECT id::boolean FROM days" \
  zx_days "SELECT id::byte FROM days" \
  zh_days "SELECT id::short FROM days" \
  zc_days "SELECT id::char FROM days" \
  zm_days "SELECT location::symbol FROM days" \
  zv_days "SELECT note::varchar FROM days" \
  zw_days "SELECT id::date FROM days" \
  zt_days "SELECT id::timestamp FROM days" \
  ky_days "SELECT kurtosis_samp(id) FROM days" \
  ky_days_grp "SELECT kurtosis_samp(id) FROM days GROUP BY location ORDER BY location" \
  ku_days "SELECT kurtosis(id) FROM days" \
  ku_days_grp "SELECT kurtosis(id) FROM days GROUP BY location ORDER BY location" \
  na_days "SELECT nanos(ts) FROM days" \
  na_days_id "SELECT nanos(id) FROM days" \
  uc_days "SELECT to_utc(ts, 'UTC') FROM days" \
  tz_days "SELECT to_timezone(ts, 'UTC') FROM days" \
  pg_days "SELECT to_pg_date(note) FROM days" \
  sm_days "SELECT current_schema() FROM days" \
  db_days "SELECT current_database() FROM days" \
  cu_days "SELECT current_user() FROM days" \
  su_days "SELECT session_user() FROM days" \
  cg_days "SELECT current_catalog() FROM days" \
  vn_days "SELECT version() FROM days" \
  pr_days "SELECT pg_is_in_recovery() FROM days" \
  ft_days "SELECT format_type(1, 1) FROM days" \
  rr_days "SELECT regexp_replace(note, 'a', 'b') FROM days" \
  cw_days "SELECT current_setting('server_version') FROM days" \
  pk_days "SELECT pg_get_partkeydef(1) FROM days" \
  gx_days "SELECT pg_get_expr(note, 1) FROM days" \
  nm_days "SELECT netmask('192.168.1.1/24') FROM days" \
  nm_dnote "SELECT netmask(note) FROM days" \
  gd_days "SELECT geo_distance_meters(0, 0, 0, 1) FROM days" \
  gw_days "SELECT geo_within_radius_latlon(0, 0, 0, 1, 200000) FROM days" \
  wn_days "SELECT within_radius(0, 0, 3, 4, 5) FROM days" \
  wb_days "SELECT within_box(0, 0, -1, -1, 1, 1) FROM days" \
  mg_days "SELECT make_geohash(2.0, 41.0, 20) FROM days" \
  uu_days "SELECT to_uuid(1, 2) FROM days" \
  je_days "SELECT json_extract('{\"a\":1}', '$.a') FROM days" \
  th_days "SELECT to_char(from_base64('YWI=')) FROM days" \
  pv_days "SELECT pg_catalog.version() FROM days" \
  ub_days "SELECT pg_catalog.pg_get_userbyid(1) FROM days" \
  tv_days "SELECT pg_catalog.pg_table_is_visible(1) FROM days" \
  ag_days "SELECT pg_catalog.age(1) FROM days" \
  qs_days "SELECT pg_catalog.current_schema() FROM days" \
  qb_days "SELECT pg_catalog.current_database() FROM days" \
  ir_days "SELECT pg_catalog.pg_is_in_recovery() FROM days" \
  kf_days "SELECT pg_catalog.pg_get_partkeydef(1) FROM days" \
  ge_days "SELECT pg_catalog.pg_get_expr(note, 1) FROM days"
HTTP="${QDB_HTTP:-http://127.0.0.1:19011/exec}"
DIFF_TMP="$ROOT_DIR/target/oracle-tmp"
mkdir -p "$DIFF_TMP"
compare_captured "$ROOT_DIR/tests/fixtures/h1" \
  symbol_subquery_match "SELECT ts,location FROM sensors WHERE location IN (SELECT location FROM sensors WHERE location = 'madrid') ORDER BY ts" \
  symbol_subquery_not_match "SELECT ts,location FROM sensors WHERE location NOT IN (SELECT location FROM sensors WHERE location = 'madrid') ORDER BY ts" \
  symbol_subquery_null "SELECT ts,location FROM sensors WHERE location IN (SELECT tag FROM sensors) ORDER BY ts" \
  symbol_subquery_empty_in "SELECT ts,location FROM sensors WHERE location IN (SELECT location FROM sensors WHERE id = 99) ORDER BY ts" \
  symbol_subquery_empty_not_in "SELECT ts,location FROM sensors WHERE location NOT IN (SELECT location FROM sensors WHERE id = 99) ORDER BY ts" \
  symbol_subquery_qualified_alias "SELECT s.ts,s.location FROM sensors AS s WHERE s.location IN (SELECT t.location FROM sensors AS t WHERE t.location = 'madrid') ORDER BY s.ts" \
  symbol_subquery_literal_guard "SELECT ts,location FROM sensors WHERE note = 'IN (SELECT x)' ORDER BY ts" \
  symbol_subquery_lower_projection "SELECT ts,location FROM sensors WHERE location IN (SELECT lower(location) FROM sensors WHERE location='madrid') ORDER BY ts" \
  symbol_subquery_concat_projection "SELECT ts,location FROM sensors WHERE location IN (SELECT concat(location, '!') FROM sensors WHERE location='madrid') ORDER BY ts" \
  symbol_subquery_min_aggregate "SELECT ts,location FROM sensors WHERE location IN (SELECT min(location) FROM sensors) ORDER BY ts" \
  symbol_subquery_string_column "SELECT ts,location FROM sensors WHERE location IN (SELECT note FROM sensors) ORDER BY ts" \
  symbol_subquery_first_aggregate "SELECT ts,location FROM sensors WHERE location IN (SELECT first(location) FROM sensors) ORDER BY ts" \
  symbol_subquery_string_agg_aggregate "SELECT ts,location FROM sensors WHERE location IN (SELECT string_agg(location, ',') FROM sensors) ORDER BY ts" \
  symbol_subquery_empty_expression_not_in "SELECT ts,location FROM sensors WHERE location NOT IN (SELECT lower(location) FROM sensors WHERE id=99) ORDER BY ts" \
  symbol_subquery_group_key "SELECT ts,location FROM sensors WHERE location IN (SELECT location FROM sensors GROUP BY location) ORDER BY ts" \
  symbol_subquery_grouped_aggregate_first "SELECT ts,location FROM sensors WHERE location IN (SELECT min(location), location FROM sensors GROUP BY location) ORDER BY ts" \
  symbol_subquery_nested_in "SELECT ts,location FROM sensors WHERE location IN (SELECT location FROM sensors WHERE location IN (SELECT location FROM sensors WHERE location='madrid')) ORDER BY ts" \
  symbol_subquery_join_left_field "SELECT ts,location FROM sensors WHERE location IN (SELECT s.location FROM sensors s JOIN sensors t ON s.id=t.id) ORDER BY ts" \
  symbol_subquery_join_right_field "SELECT ts,location FROM sensors WHERE location IN (SELECT t.location FROM sensors s JOIN sensors t ON s.id=t.id) ORDER BY ts" \
  symbol_subquery_boolean_and "SELECT ts,location FROM sensors WHERE location IN (SELECT location FROM sensors WHERE location='madrid') AND location NOT IN (SELECT location FROM sensors WHERE location='東京') ORDER BY ts" \
  symbol_subquery_boolean_or "SELECT ts,location FROM sensors WHERE location IN (SELECT location FROM sensors WHERE location='madrid') OR location IN (SELECT location FROM sensors WHERE location='東京') ORDER BY ts" \
  symbol_subquery_not_parenthesized "SELECT ts,location FROM sensors WHERE NOT (location IN (SELECT location FROM sensors WHERE location='madrid')) ORDER BY ts" \
  symbol_subquery_order_limit_asc "SELECT ts,location FROM sensors WHERE location IN (SELECT location FROM sensors ORDER BY ts LIMIT 1) ORDER BY ts" \
  symbol_subquery_order_limit_desc "SELECT ts,location FROM sensors WHERE location IN (SELECT location FROM sensors ORDER BY ts DESC LIMIT 1) ORDER BY ts" \
  symbol_subquery_null_member_not_in_varchar "SELECT ts,location FROM sensors WHERE location NOT IN (SELECT tag FROM sensors) ORDER BY ts" \
  symbol_subquery_null_member_not_in_string "SELECT ts,location FROM sensors WHERE location NOT IN (SELECT note FROM sensors) ORDER BY ts" \
  symbol_subquery_null_only_in "SELECT ts,location FROM sensors WHERE location IN (SELECT nullif(location,location) FROM sensors LIMIT 1) ORDER BY ts" \
  symbol_subquery_null_only_not_in "SELECT ts,location FROM sensors WHERE location NOT IN (SELECT nullif(location,location) FROM sensors LIMIT 1) ORDER BY ts" \
  symbol_subquery_limit0_valid "SELECT ts,location FROM sensors WHERE location IN (SELECT location FROM sensors WHERE location='madrid') LIMIT 0"
compare_captured "$ROOT_DIR/tests/fixtures/h1" \
  symbol_subquery_projection_in "SELECT ts, location IN (SELECT location FROM sensors WHERE location='madrid') AS matched FROM sensors ORDER BY ts" \
  symbol_subquery_projection_not_in_null "SELECT ts, location NOT IN (SELECT tag FROM sensors) AS unmatched FROM sensors ORDER BY ts" \
  symbol_subquery_projection_expression "SELECT ts, location IN (SELECT lower(location) FROM sensors WHERE location='madrid') AS matched FROM sensors ORDER BY ts" \
  symbol_subquery_projection_multiple "SELECT ts, location IN (SELECT location FROM sensors WHERE location='madrid') AS in_madrid, location NOT IN (SELECT tag FROM sensors) AS unmatched FROM sensors ORDER BY ts" \
  symbol_subquery_projection_where "SELECT ts, location IN (SELECT location FROM sensors WHERE location='madrid') AS in_madrid FROM sensors WHERE location NOT IN (SELECT location FROM sensors WHERE location='東京') ORDER BY ts" \
  symbol_subquery_projection_logic "SELECT ts, (location IN (SELECT location FROM sensors WHERE location='madrid') OR location IN (SELECT location FROM sensors WHERE location='東京')) AS is_known FROM sensors ORDER BY ts" \
  symbol_subquery_projection_empty_in "SELECT ts, location IN (SELECT location FROM sensors WHERE id=99) AS x FROM sensors ORDER BY ts" \
  symbol_subquery_projection_empty_not_in "SELECT ts, location NOT IN (SELECT location FROM sensors WHERE id=99) AS x FROM sensors ORDER BY ts" \
  symbol_subquery_projection_empty_in_null_lhs "SELECT ts, location IN (SELECT location FROM sensors WHERE id=99) AS x FROM sensors WHERE location IS NULL ORDER BY ts" \
  symbol_subquery_projection_qualified_outer_in "SELECT s.location IN (SELECT t.location FROM sensors t WHERE t.location='madrid') AS matched FROM sensors s ORDER BY s.ts" \
  symbol_subquery_projection_qualified_outer_not_in "SELECT s.location NOT IN (SELECT t.tag FROM sensors t) AS unmatched FROM sensors s ORDER BY s.ts" \
  symbol_subquery_projection_qualified_outer_empty_in "SELECT s.location IN (SELECT t.location FROM sensors t WHERE t.id=99) AS empty_in FROM sensors s WHERE s.location IS NULL ORDER BY s.ts"
compare_captured "$ROOT_DIR/tests/fixtures/h1" \
  symbol_subquery_projection_no_alias_in "SELECT location IN (SELECT location FROM sensors WHERE location='madrid') FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_not_in "SELECT location NOT IN (SELECT tag FROM sensors) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_empty_in "SELECT location IN (SELECT location FROM sensors WHERE id=99) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_direct_in "SELECT location IN (SELECT location FROM sensors) FROM sensors" \
  symbol_subquery_projection_no_alias_scalar_in "SELECT location IN (SELECT lower(location) FROM sensors WHERE location='madrid') FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_in_second_column "SELECT ts, location IN (SELECT location FROM sensors WHERE location='madrid') FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_aggregate "SELECT location IN (SELECT min(location) FROM sensors) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_group "SELECT location IN (SELECT location FROM sensors GROUP BY location) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_join "SELECT location IN (SELECT t.location FROM sensors s JOIN sensors t ON s.id=t.id) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_nested "SELECT location IN (SELECT location FROM sensors WHERE location IN (SELECT location FROM sensors WHERE location='madrid')) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_order_limit "SELECT location IN (SELECT location FROM sensors ORDER BY ts LIMIT 1) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_grouped_aggregate "SELECT location IN (SELECT min(location) FROM sensors GROUP BY location) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_or "SELECT (location IN (SELECT location FROM sensors WHERE location='madrid') OR location IN (SELECT location FROM sensors WHERE location='東京')) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_and "SELECT (location IN (SELECT location FROM sensors WHERE location='madrid') AND location IN (SELECT location FROM sensors WHERE location='東京')) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_not "SELECT NOT (location IN (SELECT location FROM sensors WHERE location='madrid')) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_not_in_or "SELECT (location NOT IN (SELECT tag FROM sensors) OR location IN (SELECT location FROM sensors WHERE location='東京')) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_empty_or_match "SELECT (location IN (SELECT location FROM sensors WHERE id=99) OR location IN (SELECT location FROM sensors WHERE location='madrid')) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_empty_and_match "SELECT (location IN (SELECT location FROM sensors WHERE id=99) AND location IN (SELECT location FROM sensors WHERE location='madrid')) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_empty_not_in_and_match "SELECT (location NOT IN (SELECT location FROM sensors WHERE id=99) AND location IN (SELECT location FROM sensors WHERE location='madrid')) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_not_empty_in "SELECT NOT (location IN (SELECT location FROM sensors WHERE id=99)) FROM sensors ORDER BY ts" \
  symbol_subquery_projection_no_alias_empty_or_empty "SELECT (location IN (SELECT location FROM sensors WHERE id=99) OR location IN (SELECT location FROM sensors WHERE id=98)) FROM sensors ORDER BY ts"

if curl -sf -G "$HTTP" --data-urlencode "query=SELECT count() FROM sensors" -o "$DIFF_TMP/qdb-diff-count.json"; then
  DIFF_H1="$ROOT_DIR/tests/fixtures/h1" DIFF_H2="$ROOT_DIR/tests/fixtures/h2" DIFF_BIN="$BIN" python3 - "$HTTP" << 'PY'
import json, os, subprocess, sys, urllib.error, urllib.parse, urllib.request
http = sys.argv[1]
queries = [
    (os.environ["DIFF_H1"], "SELECT * FROM sensors ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id, note, location, tag FROM sensors WHERE id > 1"),
    (os.environ["DIFF_H1"], "SELECT ts, location, tag FROM sensors WHERE location = 'madrid' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id, ok FROM sensors WHERE ok = true ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = 1 OR id = 2 ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = 1 AND ok = true ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = 1 OR id = 2 AND ok = false ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE (id = 1 OR id = 2) AND ok = false ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT s.id FROM sensors AS s WHERE s.id = 1 OR s.id = 2 ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = 1 AND id BETWEEN 1 AND 2 ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = NULL OR id = -1 ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id IN (1, -1) ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id NOT IN (1, -1) ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id IN (NULL, 1) ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id NOT IN (NULL, 1) ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT s.id FROM sensors AS s WHERE s.id IN (1, -1) ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id IN (1, 1) ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id IN (1, -1) AND ok = false ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = 1 OR id IN (-1, 2) ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT note FROM sensors WHERE note IN ('alpha', '') ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id NOT IN (1, NULL) OR id = 1 ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id, note FROM sensors WHERE note LIKE 'a%' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id, note FROM sensors WHERE note ILIKE 'A%' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id, note FROM sensors WHERE note NOT LIKE 'a%' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id, note FROM sensors WHERE note NOT ILIKE 'A%' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note LIKE NULL ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note NOT LIKE NULL ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note LIKE '' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note NOT LIKE '' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT s.id FROM sensors AS s WHERE s.note ILIKE 'A%' ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note LIKE 'a\\%' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note LIKE 'a_pha' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note LIKE 'a%' AND ok = true ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = 2 OR note ILIKE 'A%' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE location ILIKE 'MA%' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note NOT ILIKE 'A%' OR id = 1 ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id, note FROM sensors WHERE note ~ '^a' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id, note FROM sensors WHERE note ~ 'a.*' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id, note FROM sensors WHERE note !~ 'a.*' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note ~ '[a-z]+' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note ~ 'alpha|βeta' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note ~ '^β' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note ~ '^\\x{03B2}' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note ~ NULL ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note !~ NULL ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note ~ '' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note !~ '' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT s.id FROM sensors AS s WHERE s.note ~ '^a' ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE location ~ '^ma' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note ~ '^a' AND ok = true ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = 2 OR note ~ '^a' ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note !~ '^a' OR id = 1 ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note ~ NULL"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT id = 1 ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT (id = 1 OR id = -1) ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT id = 1 AND ok = true ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = 1 OR NOT id = -1 ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT NOT (id = 1) ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT (note ~ '^a') ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT (id IN (1, -1)) ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT ok ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE ok ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE true ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE false ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT NULL ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT false ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT (id = 1) AND ok ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT s.id FROM sensors AS s WHERE NOT (s.note ~ '^a') ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT (id = 1) LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = id ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id <> id ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id >= id ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id <= id ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = flags ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id != flags ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE reading = score ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE reading > score ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE reading = id ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE note = location ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE location < tag ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = location ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = ch ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE day < ts ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE ts < day ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE ok = ok ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT s.id FROM sensors AS s WHERE s.reading = s.score ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = flags OR reading > score AND ok = true ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE NOT (id = flags) ORDER BY ts"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id = flags LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY id LIMIT 2"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY ts LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors LIMIT 2"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id != NULL ORDER BY id LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY id LIMIT -1"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY id LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY id LIMIT 1, 3"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY id LIMIT -2, 1"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY id LIMIT ,2"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY id DESC"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY id DESC LIMIT 2"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY id DESC LIMIT -1"),
    (os.environ["DIFF_H1"], "SELECT reading FROM sensors ORDER BY reading"),
    (os.environ["DIFF_H1"], "SELECT reading FROM sensors ORDER BY reading DESC"),
    (os.environ["DIFF_H1"], "SELECT note FROM sensors ORDER BY note DESC"),
    (os.environ["DIFF_H1"], "SELECT location FROM sensors ORDER BY location DESC"),
    (os.environ["DIFF_H1"], "SELECT score FROM sensors ORDER BY score DESC"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY location, id"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY location, id DESC"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY location DESC, id"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY reading, id"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY reading DESC, id"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY location, id LIMIT 2"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors ORDER BY ts, id DESC LIMIT -2, 1"),
    (os.environ["DIFF_H1"], "SELECT count() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count() FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT count() FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT count() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT count() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id, count() FROM sensors GROUP BY id"),
    (os.environ["DIFF_H1"], "SELECT id, count() FROM sensors GROUP BY id ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT id, count() FROM sensors GROUP BY id ORDER BY id DESC"),
    (os.environ["DIFF_H1"], "SELECT id, count() FROM sensors GROUP BY id ORDER BY id LIMIT 2"),
    (os.environ["DIFF_H1"], "SELECT id, count() FROM sensors GROUP BY id ORDER BY id LIMIT -2, 1"),
    (os.environ["DIFF_H1"], "SELECT id, count() FROM sensors GROUP BY id ORDER BY id LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id, count(note) FROM sensors GROUP BY id ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT id, count(ch) FROM sensors GROUP BY id ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT id, count(b) FROM sensors GROUP BY id ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT location, count() FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT note, count() FROM sensors GROUP BY note ORDER BY note"),
    (os.environ["DIFF_H1"], "SELECT reading, count() FROM sensors GROUP BY reading ORDER BY reading"),
    (os.environ["DIFF_H1"], "SELECT ch, count() FROM sensors GROUP BY ch ORDER BY ch"),
    (os.environ["DIFF_H1"], "SELECT id, count() FROM sensors WHERE id > 100 GROUP BY id"),
    (os.environ["DIFF_H1"], "SELECT location, count() FROM sensors WHERE location = 'madrid' GROUP BY location"),
    (os.environ["DIFF_H1"], "SELECT ID, COUNT() FROM sensors GROUP BY ID ORDER BY ID"),
    (os.environ["DIFF_H1"], "SELECT count() FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT min(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT max(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT max(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT max(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(id) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT min(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT max(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(ch) FROM sensors WHERE ch = ''"),
    (os.environ["DIFF_H1"], "SELECT min(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT max(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT max(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT max(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT max(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT max(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT max(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT MIN(ID) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT min(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT location, min(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT location, min(id) FROM sensors GROUP BY location ORDER BY min(id)"),
    (os.environ["DIFF_H1"], "SELECT location, max(note) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT id, max(reading) FROM sensors GROUP BY id ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT location, min(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT sum(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sum(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sum(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sum(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sum(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sum(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sum(b) FROM sensors WHERE b = 0"),
    (os.environ["DIFF_H1"], "SELECT sum(id) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT sum(reading) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT sum(reading) FROM sensors WHERE reading = 0.0"),
    (os.environ["DIFF_H1"], "SELECT sum(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sum(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sum(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT SUM(ID) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sum(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT location, sum(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT sum(id) FROM sensors GROUP BY location ORDER BY sum(id)"),
    (os.environ["DIFF_H1"], "SELECT id, sum(reading) FROM sensors GROUP BY id ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT location, sum(score) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT avg(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT avg(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT avg(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT avg(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT avg(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT avg(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT avg(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT avg(id) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT avg(reading) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT avg(reading) FROM sensors WHERE reading = 0.0"),
    (os.environ["DIFF_H1"], "SELECT avg(b) FROM sensors WHERE b = 0"),
    (os.environ["DIFF_H1"], "SELECT avg(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT avg(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT avg(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT AVG(ID) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT avg(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT location, avg(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT id, avg(reading) FROM sensors GROUP BY id ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT location, avg(id) FROM sensors GROUP BY location ORDER BY avg(id)"),
    (os.environ["DIFF_H1"], "SELECT first(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first(id) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT first(reading) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT last(note) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT first(ch) FROM sensors WHERE ch = ''"),
    (os.environ["DIFF_H1"], "SELECT FIRST(ID) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT last(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT location, first(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT location, last(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT id, first(reading) FROM sensors GROUP BY id ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT location, first(id) FROM sensors GROUP BY location ORDER BY first(id)"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(id) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(id) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(note) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(ch) FROM sensors WHERE ch = ''"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(reading) FROM sensors WHERE reading = 0.0"),
    (os.environ["DIFF_H1"], "SELECT COUNT_DISTINCT(ID) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT count_distinct(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT location, count_distinct(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT location, count_distinct(note) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT location, count_distinct(ch) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT location, count_distinct(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT id, count_distinct(note) FROM sensors GROUP BY id ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT location, count_distinct(note) FROM sensors GROUP BY location ORDER BY count_distinct(note)"),
    (os.environ["DIFF_H1"], "SELECT concat(note, location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat(note, '!') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat('pre-', location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat(note, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat(ch, note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat(id, note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat(reading, '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat(day, '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat(ts, '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat(ok, '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat(flags, '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT CONCAT(NOTE, LOCATION) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat( note , location ) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat('it''s', '!') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT concat(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat(note, location, tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT concat(note, location) FROM sensors ORDER BY concat(note, location)"),
    (os.environ["DIFF_H1"], "SELECT concat(note, location) FROM sensors ORDER BY note"),
    (os.environ["DIFF_H1"], "SELECT id, concat(note, location) FROM sensors ORDER BY concat(note, location)"),
    (os.environ["DIFF_H1"], "SELECT concat(note, location) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT concat(note, location) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT length(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT length(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT length(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT length(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT length('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT length(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT length('βeta') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT length('東京') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT LENGTH(NOTE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT length(note) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT length(note) FROM sensors ORDER BY length(note)"),
    (os.environ["DIFF_H1"], "SELECT id, length(note) FROM sensors ORDER BY length(note)"),
    (os.environ["DIFF_H1"], "SELECT length(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT lower(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT lower(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT lower(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT lower(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT lower('BETA') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lower('Héllo') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lower('東京') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lower('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lower(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT LOWER(NOTE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT lower(note) FROM sensors ORDER BY lower(note)"),
    (os.environ["DIFF_H1"], "SELECT id, lower(note) FROM sensors ORDER BY lower(note)"),
    (os.environ["DIFF_H1"], "SELECT lower(note) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT lower(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT upper(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT upper(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT upper(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT upper(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT upper('βeta') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT upper('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT upper(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT UPPER(NOTE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT upper(note) FROM sensors ORDER BY upper(note)"),
    (os.environ["DIFF_H1"], "SELECT id, upper(note) FROM sensors ORDER BY upper(note)"),
    (os.environ["DIFF_H1"], "SELECT upper(note) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT upper(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT left(note, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT right(note, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT right(s.note, 2) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT left(location, 3) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT right(tag, 4) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT left(ch, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT left(note, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT left(note, 10) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT left(note, -1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT right(note, -2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT left('βeta', 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT right('東京', 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT left(null, 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT left('', 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT LEFT(NOTE, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT left(note, 2) FROM sensors ORDER BY left(note, 2)"),
    (os.environ["DIFF_H1"], "SELECT id, left(note, 1) FROM sensors ORDER BY left(note, 1)"),
    (os.environ["DIFF_H1"], "SELECT right(note, 2) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT left(note, 2) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT left(note, location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT left(note, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(note, 1, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(note, 0, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(note, 1, 10) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(note, -1, 4) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(note, -2, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(note, 0, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(note, 6, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring('βeta', 1, 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT substring(null, 1, 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT substring('', 1, 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT SUBSTRING(NOTE, 1, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(ch, 1, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(tag, 2, 3) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(location, 1, 3) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(note, 2, 4) FROM sensors ORDER BY substring(note, 2, 4)"),
    (os.environ["DIFF_H1"], "SELECT id, substring(note, 1, 1) FROM sensors ORDER BY substring(note, 1, 1)"),
    (os.environ["DIFF_H1"], "SELECT substring(note, 1, 2) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT substring(note, 1, 2) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT substring(note, location, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(note, flags, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(note, null, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT substring(note, code, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT trim(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT trim(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT trim(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT trim(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT trim('  BETA  ') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT trim(' a b ') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT trim('βeta') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT trim('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT trim(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT trim('  ') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT trim('\t ab \t') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TRIM(NOTE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT trim(note) FROM sensors ORDER BY trim(note)"),
    (os.environ["DIFF_H1"], "SELECT id, trim(note) FROM sensors ORDER BY trim(note)"),
    (os.environ["DIFF_H1"], "SELECT trim(note) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT trim(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT ltrim('  a b  ') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT rtrim('  a b  ') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ltrim('  ') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT rtrim(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT rtrim('\t ab ') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ltrim(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT rtrim(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ltrim(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT rtrim(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ltrim(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT LTRIM(NOTE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ltrim(note) FROM sensors ORDER BY ltrim(note)"),
    (os.environ["DIFF_H1"], "SELECT id, rtrim(note) FROM sensors ORDER BY rtrim(note)"),
    (os.environ["DIFF_H1"], "SELECT ltrim(note) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT rtrim(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT replace(note, 'a', 'X') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT replace(s.note, 'a', 'A') FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT replace(note, 'ta', '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT replace('βeta', 'β', 'B') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT replace(null, 'a', 'b') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT replace('ab', null, 'c') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT replace('ab', 'a', null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT replace('', 'a', 'b') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT replace('aaa', 'a', 'bb') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT replace('aaa', 'aa', 'b') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT replace('abc', '', 'x') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT REPLACE(NOTE, 'a', 'A') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT replace(note, 'a', 'X') FROM sensors ORDER BY replace(note, 'a', 'X')"),
    (os.environ["DIFF_H1"], "SELECT id, replace(note, 'a', 'X') FROM sensors ORDER BY replace(note, 'a', 'X')"),
    (os.environ["DIFF_H1"], "SELECT replace(note, 'a', 'X') FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT replace(note, 'a', 'X') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT replace(note, 'a', location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT replace('ab', location, 'x') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT replace('', location, 'x') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT replace(tag, '0', 'x') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT starts_with(note, 'a') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT starts_with(s.note, 'a'), starts_with(s.note, '') FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT starts_with(note, 'β') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT starts_with(note, '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT starts_with(note, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT starts_with(null, 'a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT starts_with('', 'a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT starts_with('alpha', 'alp') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT starts_with('alpha', 'alphaextra') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT starts_with('Alpha', 'a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT STARTS_WITH(NOTE, 'a') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT starts_with(note, 'a') FROM sensors ORDER BY starts_with(note, 'a')"),
    (os.environ["DIFF_H1"], "SELECT id, starts_with(note, 'a') FROM sensors ORDER BY starts_with(note, 'a')"),
    (os.environ["DIFF_H1"], "SELECT starts_with(note, '') FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT starts_with(note, 'a') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT starts_with(ch, 'A') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT starts_with(tag, '0') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT starts_with(location, '東') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT strpos(note, 'a') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT strpos(s.note, 'a'), strpos(s.note, '') FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT strpos(note, 'ph') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT strpos(note, 'z') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT strpos(note, '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT strpos(note, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT strpos(null, 'a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT strpos('', 'a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT strpos('βeta', 'β') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT strpos('aaa', 'aa') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT STRPOS(NOTE, 'a') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT strpos(note, 'a') FROM sensors ORDER BY strpos(note, 'a')"),
    (os.environ["DIFF_H1"], "SELECT id, strpos(note, 'a') FROM sensors ORDER BY strpos(note, 'a')"),
    (os.environ["DIFF_H1"], "SELECT strpos(note, 'a') FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT strpos(note, 'a') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT strpos(note, location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT strpos(tag, '0') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT strpos(ch, 'A') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT position(note, 'a') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT position(s.note, 'a'), position(s.note, '') FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT split_part(note, 'a', 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT split_part(s.note, 'a', 1), split_part(s.note, 'a', 2) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT split_part(note, 'a', 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT split_part(note, 'a', 3) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT split_part('a-b-c', '-', 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT split_part('a-b-c', '-', -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT split_part('a-b-c', '-', 4) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT split_part('a--b', '-', 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT split_part(note, '', 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT split_part('abc', '', -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT split_part(null, 'a', 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT split_part('ab', null, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT split_part(note, 'a', null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT SPLIT_PART(NOTE, 'a', 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT split_part(note, 'a', 1) FROM sensors ORDER BY split_part(note, 'a', 1)"),
    (os.environ["DIFF_H1"], "SELECT id, split_part(note, 'a', 1) FROM sensors ORDER BY split_part(note, 'a', 1)"),
    (os.environ["DIFF_H1"], "SELECT split_part(note, 'a', 1) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT split_part(note, 'a', 1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT to_lowercase(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_uppercase(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_uppercase('β') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TO_LOWERCASE(NOTE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_lowercase(note) FROM sensors ORDER BY to_lowercase(note)"),
    (os.environ["DIFF_H1"], "SELECT to_uppercase(note) FROM sensors ORDER BY to_uppercase(note)"),
    (os.environ["DIFF_H1"], "SELECT id, to_lowercase(note) FROM sensors ORDER BY to_lowercase(note)"),
    (os.environ["DIFF_H1"], "SELECT to_lowercase(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_lowercase(note) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT to_lowercase(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT to_uppercase(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_uppercase(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT lpad(note, 6, 'x') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT rpad(note, 6, 'x') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT lpad('ab', 5, 'xy') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lpad('abc', 2, 'x') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT rpad('abc', 2, 'x') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lpad('ab', 0, 'x') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lpad('ab', -1, 'x') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lpad(null, 3, 'x') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lpad('ab', null, 'x') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lpad('ab', 3, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lpad('ab', 3, '') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT lpad(note, 3) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT rpad(note, 3) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT lpad(note, flags, 'x') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT lpad(note, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT lpad(ch, 3, 'x') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT lpad(note, 6, location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT LPAD(NOTE, 6, 'x') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT rpad(note, 6, 'x') FROM sensors ORDER BY rpad(note, 6, 'x')"),
    (os.environ["DIFF_H1"], "SELECT lpad(note, 6, 'x') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT quote_ident(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quote_ident(s.note) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT quote_ident('a\"b') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT quote_ident('a b') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT quote_ident('a-b') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT quote_ident('Alpha') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT quote_ident('a$b') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT quote_ident('1a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT quote_ident(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT quote_ident('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT quote_ident(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quote_ident(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT QUOTE_IDENT(NOTE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quote_ident(note) FROM sensors ORDER BY quote_ident(note)"),
    (os.environ["DIFF_H1"], "SELECT id, quote_ident(note) FROM sensors ORDER BY quote_ident(note)"),
    (os.environ["DIFF_H1"], "SELECT quote_ident(note) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT quote_ident(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT length_bytes(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT length_bytes(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT length_bytes('β') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT length_bytes('東京') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT length_bytes(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT length_bytes('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT length_bytes(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT LENGTH_BYTES(NOTE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT length_bytes(note) FROM sensors ORDER BY length_bytes(note)"),
    (os.environ["DIFF_H1"], "SELECT id, length_bytes(note) FROM sensors ORDER BY length_bytes(note)"),
    (os.environ["DIFF_H1"], "SELECT length_bytes(note) FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT length_bytes(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(s.id) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(1024) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(1500) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(1048576) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(1023) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(-1024) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(9223372036854775807) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT SIZE_PRETTY(ID) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(id) FROM sensors ORDER BY size_pretty(id)"),
    (os.environ["DIFF_H1"], "SELECT id, size_pretty(id) FROM sensors ORDER BY size_pretty(id)"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT size_pretty(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT abs(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT abs(s.id) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT abs(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT abs(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT abs(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT abs(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT abs(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT abs(-1.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT abs(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT abs(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ABS(ID) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT abs(id) FROM sensors ORDER BY abs(id)"),
    (os.environ["DIFF_H1"], "SELECT id, abs(id) FROM sensors ORDER BY abs(id)"),
    (os.environ["DIFF_H1"], "SELECT abs(reading) FROM sensors ORDER BY abs(reading)"),
    (os.environ["DIFF_H1"], "SELECT abs(id) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT abs(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT round(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round(s.reading) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT round(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round(1.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round(2.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round(-1.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round(reading, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round(1.25, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round(-1.25, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round(15, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round(reading, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round(1.5, 20) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ROUND(READING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round(id) FROM sensors ORDER BY round(id)"),
    (os.environ["DIFF_H1"], "SELECT id, round(id) FROM sensors ORDER BY round(id)"),
    (os.environ["DIFF_H1"], "SELECT round(id) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT round(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT floor(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT floor(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT floor(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT floor(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT floor(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT floor(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT floor(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT floor(1.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT floor(-1.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT floor(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT floor(3000000000) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT floor(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT FLOOR(READING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT floor(id) FROM sensors ORDER BY floor(id)"),
    (os.environ["DIFF_H1"], "SELECT floor(score) FROM sensors ORDER BY floor(score)"),
    (os.environ["DIFF_H1"], "SELECT floor(reading) FROM sensors ORDER BY floor(reading)"),
    (os.environ["DIFF_H1"], "SELECT id, floor(id) FROM sensors ORDER BY floor(id)"),
    (os.environ["DIFF_H1"], "SELECT floor(id) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT floor(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT ceil(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ceil(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT ceil(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ceil(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ceil(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ceil(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ceil(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ceil(1.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ceil(-1.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ceil(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ceil(3000000000) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ceil(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT CEIL(READING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ceiling(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ceil(id) FROM sensors ORDER BY ceil(id)"),
    (os.environ["DIFF_H1"], "SELECT ceil(score) FROM sensors ORDER BY ceil(score)"),
    (os.environ["DIFF_H1"], "SELECT ceil(reading) FROM sensors ORDER BY ceil(reading)"),
    (os.environ["DIFF_H1"], "SELECT id, ceil(id) FROM sensors ORDER BY ceil(id)"),
    (os.environ["DIFF_H1"], "SELECT ceil(id) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT ceil(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT sign(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sign(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT sign(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sign(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sign(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sign(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sign(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sign(-1.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sign(-0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sign(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sign(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sign(3000000000) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sign(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT SIGN(READING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sign(id) FROM sensors ORDER BY sign(id)"),
    (os.environ["DIFF_H1"], "SELECT sign(score) FROM sensors ORDER BY sign(score)"),
    (os.environ["DIFF_H1"], "SELECT sign(reading) FROM sensors ORDER BY sign(reading)"),
    (os.environ["DIFF_H1"], "SELECT id, sign(id) FROM sensors ORDER BY sign(id)"),
    (os.environ["DIFF_H1"], "SELECT sign(id) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT sign(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT sqrt(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sqrt(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT sqrt(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sqrt(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sqrt(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sqrt(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sqrt(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sqrt(4) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sqrt(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sqrt(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT SQRT(READING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sqrt(id) FROM sensors ORDER BY sqrt(id)"),
    (os.environ["DIFF_H1"], "SELECT sqrt(reading) FROM sensors ORDER BY sqrt(reading)"),
    (os.environ["DIFF_H1"], "SELECT id, sqrt(id) FROM sensors ORDER BY sqrt(id)"),
    (os.environ["DIFF_H1"], "SELECT sqrt(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT sqrt(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT power(reading, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT power(s.reading, 2) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT power(score, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT power(id, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT power(flags, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT power(b, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT power(code, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT power(-2, 3) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT power(4, 0.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT power(-2, 0.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT power(0, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT power(0, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT power(-0.0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT power(null, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT power(reading, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT power(reading, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT power(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT POWER(READING, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT power(id, 2) FROM sensors ORDER BY power(id, 2)"),
    (os.environ["DIFF_H1"], "SELECT id, power(id, 2) FROM sensors ORDER BY power(id, 2)"),
    (os.environ["DIFF_H1"], "SELECT power(id, 2) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT power(id, 2) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT ln(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ln(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT ln(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ln(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ln(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ln(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ln(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ln(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ln(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ln(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ln(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT LN(READING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ln(id) FROM sensors ORDER BY ln(id)"),
    (os.environ["DIFF_H1"], "SELECT ln(reading) FROM sensors ORDER BY ln(reading)"),
    (os.environ["DIFF_H1"], "SELECT id, ln(id) FROM sensors ORDER BY ln(id)"),
    (os.environ["DIFF_H1"], "SELECT ln(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ln(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT log(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT log(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT log(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT log(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT log(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT log(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT log(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT log(10) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT log(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT log(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT log(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT LOG(READING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT log(id) FROM sensors ORDER BY log(id)"),
    (os.environ["DIFF_H1"], "SELECT log(reading) FROM sensors ORDER BY log(reading)"),
    (os.environ["DIFF_H1"], "SELECT id, log(id) FROM sensors ORDER BY log(id)"),
    (os.environ["DIFF_H1"], "SELECT log(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT log(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT exp(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT exp(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT exp(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT exp(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT exp(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT exp(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT exp(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT exp(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT exp(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT exp(-0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT exp(1000) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT exp(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT EXP(READING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT exp(id) FROM sensors ORDER BY exp(id)"),
    (os.environ["DIFF_H1"], "SELECT exp(reading) FROM sensors ORDER BY exp(reading)"),
    (os.environ["DIFF_H1"], "SELECT id, exp(id) FROM sensors ORDER BY exp(id)"),
    (os.environ["DIFF_H1"], "SELECT exp(id) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT exp(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT pi() FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pi() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT PI() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id, pi() FROM sensors ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT pi() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pi() FROM sensors ORDER BY pi()"),
    (os.environ["DIFF_H1"], "SELECT pi() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT greatest(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT greatest(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT greatest(code, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT greatest(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT greatest(id, flags, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT greatest(null, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT greatest(null, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT greatest(-0.0, 0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT greatest(0.0, -0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT greatest(-1.5, -0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT greatest(code, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT greatest(1.5, 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT greatest(3000000000, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT greatest(score, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT greatest(b, code, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT GREATEST(ID, FLAGS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT greatest(id, flags) FROM sensors ORDER BY greatest(id, flags)"),
    (os.environ["DIFF_H1"], "SELECT greatest(reading) FROM sensors ORDER BY greatest(reading)"),
    (os.environ["DIFF_H1"], "SELECT greatest(score) FROM sensors ORDER BY greatest(score)"),
    (os.environ["DIFF_H1"], "SELECT greatest(flags) FROM sensors ORDER BY greatest(flags)"),
    (os.environ["DIFF_H1"], "SELECT greatest(id, flags) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT greatest(id, flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT least(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT least(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT least(code, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT least(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT least(id, flags, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT least(null, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT least(null, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT least(-0.0, 0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT least(0.0, -0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT least(-1.5, -0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT least(code, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT least(1.5, 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT least(3000000000, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT least(score, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT least(b, code, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT least(flags, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT least(id, 10) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT LEAST(ID, FLAGS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT least(id, flags) FROM sensors ORDER BY least(id, flags)"),
    (os.environ["DIFF_H1"], "SELECT least(reading) FROM sensors ORDER BY least(reading)"),
    (os.environ["DIFF_H1"], "SELECT least(score) FROM sensors ORDER BY least(score)"),
    (os.environ["DIFF_H1"], "SELECT least(flags) FROM sensors ORDER BY least(flags)"),
    (os.environ["DIFF_H1"], "SELECT least(id, flags) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT least(id, flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT round_down(reading, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_down(reading, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_down(score, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_down(score, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_down(1.5, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_down(-1.5, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_down(-1.29, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_down(1.29, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_down(15, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_down(-15, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_down(-0.0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_down(1.29, 16) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_down(reading, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_down(reading, 20) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_down(null, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_down(id, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_down(code, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ROUND_DOWN(READING, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_down(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_down(reading, 1) FROM sensors ORDER BY round_down(reading, 1)"),
    (os.environ["DIFF_H1"], "SELECT round_down(id, 0) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT round_down(id, 0) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT round_up(reading, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_up(reading, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_up(score, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_up(score, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_up(1.5, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_up(-1.5, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_up(-1.21, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_up(1.21, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_up(15, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_up(-15, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_up(-0.0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_up(1.21, 16) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_up(reading, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_up(reading, 20) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_up(null, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_up(id, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_up(code, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ROUND_UP(READING, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_up(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_up(reading, 1) FROM sensors ORDER BY round_up(reading, 1)"),
    (os.environ["DIFF_H1"], "SELECT round_up(id, 0) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT round_up(id, 0) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(reading, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(reading, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(score, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(score, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(1.5, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(2.5, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(-1.5, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(-2.5, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(0.0, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(-0.0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(1.25, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(1.35, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(15, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(-15, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(1.25, 16) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(reading, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(reading, 20) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(null, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(id, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(code, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ROUND_HALF_EVEN(READING, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(reading, 0) FROM sensors ORDER BY round_half_even(reading, 0)"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(id, 0) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT round_half_even(id, 0) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT coalesce(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(flags, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(score, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(note, 'x') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(location, note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(reading, 0.0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(-0.0, 1.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT coalesce(note, null, 'z') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT COALESCE(NOTE, 'x') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(null, id, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(code, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(b, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(score, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(reading, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(code, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(b, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(ch, 'Z') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT coalesce(null, code) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT coalesce(null, ch) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT coalesce(id, flags) FROM sensors ORDER BY coalesce(id, flags)"),
    (os.environ["DIFF_H1"], "SELECT coalesce(reading, 0.0) FROM sensors ORDER BY coalesce(reading, 0.0)"),
    (os.environ["DIFF_H1"], "SELECT coalesce(note, tag) FROM sensors ORDER BY coalesce(note, tag)"),
    (os.environ["DIFF_H1"], "SELECT coalesce(note, 'x') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT coalesce(id, flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT nullif(id, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(flags, 10) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(reading, 1.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(score, 1.25) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(note, 'alpha') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(note, '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(location, 'madrid') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(tag, 'v1') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(code, 7) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(b, 3) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(ch, 'A') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(null, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT nullif(-0.0, 0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT nullif(reading, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(id, 1.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(flags, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(1, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(ch, 'β') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(note, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif('', '') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT nullif(code, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(score, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(ch, 'ab') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif('A', ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT NULLIF(NOTE, 'alpha') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nullif(id, flags) FROM sensors ORDER BY nullif(id, flags)"),
    (os.environ["DIFF_H1"], "SELECT nullif(reading, 1.5) FROM sensors ORDER BY nullif(reading, 1.5)"),
    (os.environ["DIFF_H1"], "SELECT nullif(note, 'alpha') FROM sensors ORDER BY nullif(note, 'alpha')"),
    (os.environ["DIFF_H1"], "SELECT nullif(note, 'alpha') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT nullif(id, 1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS INT) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS DOUBLE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS SHORT) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS BYTE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS BOOLEAN) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS STRING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS TIMESTAMP) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS DATE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS CHAR) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(flags AS LONG) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(flags AS BOOLEAN) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(reading AS LONG) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(reading AS INT) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(reading AS FLOAT) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(reading AS STRING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(score AS DOUBLE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(score AS STRING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(code AS INT) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(b AS INT) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(ok AS INT) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(ok AS STRING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(ch AS STRING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(note AS VARCHAR) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(note AS SYMBOL) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(note AS LONG) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(location AS STRING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(ts AS STRING) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(ts AS LONG) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(ts AS DATE) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT CAST(ID AS INT) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(id as int) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS INT) FROM sensors ORDER BY cast(id AS INT)"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS INT) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT cast(id AS INT) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT dateadd('d', 1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('h', -1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('M', 1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('M', -1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('y', 1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('m', 1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('w', 1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('s', 1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('n', 1500, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('H', 1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('T', 1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('u', 1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('d', flags, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT DATEADD('d', 1, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT dateadd('d', 1, ts) FROM sensors ORDER BY dateadd('d', 1, ts)"),
    (os.environ["DIFF_H1"], "SELECT dateadd('d', flags, ts) FROM sensors ORDER BY dateadd('d', flags, ts)"),
    (os.environ["DIFF_H1"], "SELECT dateadd('d', 1, ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT dateadd('d', 1, ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT datediff('d', ts, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT datediff('s', ts, '2020-01-02T03:04:06.000000Z') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT datediff('h', ts, '2020-01-02T06:04:05.000000Z') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT datediff('M', ts, '2020-02-02T03:04:04.000000Z') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT datediff('M', ts, '2020-02-02T03:04:05.000000Z') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT datediff('u', ts, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT datediff('d', ts, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT datediff('x', ts, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT DATEDIFF('s', ts, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT datediff('s', ts, '2020-01-02T03:04:06.000000Z') FROM sensors ORDER BY datediff('s', ts, '2020-01-02T03:04:06.000000Z')"),
    (os.environ["DIFF_H1"], "SELECT datediff('s', ts, '2020-01-02T03:04:06.000000Z') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT datediff('d', ts, ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT year(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT year(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT year('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT year('2019-12-31T23:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT YEAR(TS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT year(id) FROM sensors ORDER BY year(id)"),
    (os.environ["DIFF_H1"], "SELECT year(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT year(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT month(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT month(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT month('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT month('2019-12-31T23:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT MONTH(TS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT month(id) FROM sensors ORDER BY month(id)"),
    (os.environ["DIFF_H1"], "SELECT month(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT month(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT day(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT day(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT day('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT day('2019-12-31T23:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT DAY(TS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT day(id) FROM sensors ORDER BY day(id)"),
    (os.environ["DIFF_H1"], "SELECT day(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT day(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT hour(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT hour(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT hour('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT hour('2019-12-31T23:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT HOUR(TS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT hour(id) FROM sensors ORDER BY hour(id)"),
    (os.environ["DIFF_H1"], "SELECT hour(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT hour(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT minute(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT minute(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT minute('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT minute('2019-12-31T23:59:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT MINUTE(TS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT minute(id) FROM sensors ORDER BY minute(id)"),
    (os.environ["DIFF_H1"], "SELECT minute(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT minute(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT second(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT second(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT second('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT second('2019-12-31T23:59:59.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT SECOND(TS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT second(id) FROM sensors ORDER BY second(id)"),
    (os.environ["DIFF_H1"], "SELECT second(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT second(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT millis(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT millis(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT millis('2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT millis('2020-01-02T03:04:05.123999Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT MILLIS(TS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT millis(id) FROM sensors ORDER BY millis(id)"),
    (os.environ["DIFF_H1"], "SELECT millis(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT millis(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT micros(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT micros(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT micros('2020-01-02T03:04:05.000123Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT micros('2020-01-02T03:04:05.001123Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT MICROS(TS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT micros(id) FROM sensors ORDER BY micros(id)"),
    (os.environ["DIFF_H1"], "SELECT micros(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT micros(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT day_of_week(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT day_of_week(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT day_of_week('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT day_of_week('2020-01-05T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT day_of_week('2020-01-06T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT DAY_OF_WEEK(TS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT day_of_week(id) FROM sensors ORDER BY day_of_week(id)"),
    (os.environ["DIFF_H1"], "SELECT day_of_week(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT day_of_week(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT week_of_year(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT week_of_year(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT week_of_year('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT week_of_year('2019-12-29T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT week_of_year('2020-12-31T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT week_of_year('2021-01-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT WEEK_OF_YEAR(TS) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT week_of_year(id) FROM sensors ORDER BY week_of_year(id)"),
    (os.environ["DIFF_H1"], "SELECT week_of_year(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT week_of_year(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('day', ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('year', id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('minute', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('week', id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('millennium', ts) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('century', '2008-01-01T04:15:11.123000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('decade', '2008-01-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('quarter', '2020-05-15T12:30:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('millisecond', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT DATE_TRUNC('day', TS) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('hour', id) FROM sensors ORDER BY date_trunc('hour', id)"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('day', ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT date_trunc('day', ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('d', ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('y', id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('2h', id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('3d', '2020-01-05T12:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('3d', id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('2M', '2020-05-15T12:30:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('2y', '2021-06-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('2w', ts) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('5T', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('10U', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TIMESTAMP_FLOOR('d', TS) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('h', id) FROM sensors ORDER BY timestamp_floor('h', id)"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('d', ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_floor('d', ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT timestamp_ceil('d', ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT timestamp_ceil('y', id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT timestamp_ceil('h', id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT timestamp_ceil('w', '2020-01-06T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_ceil('M', '2020-05-15T12:30:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_ceil('T', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_ceil('U', '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TIMESTAMP_CEIL('d', TS) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_ceil('h', id) FROM sensors ORDER BY timestamp_ceil('h', id)"),
    (os.environ["DIFF_H1"], "SELECT timestamp_ceil('d', ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_ceil('d', ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT is_leap_year(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT is_leap_year(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT is_leap_year('2020-01-02T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_leap_year('2019-12-31T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_leap_year('1900-01-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_leap_year('2000-01-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_leap_year(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT IS_LEAP_YEAR(TS) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_leap_year(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT is_leap_year(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT days_in_month(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT days_in_month(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT days_in_month('2020-02-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT days_in_month('2019-02-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT days_in_month('1900-02-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT days_in_month('2000-02-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT days_in_month('2020-04-15T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT days_in_month(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT DAYS_IN_MONTH(TS) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT days_in_month(id) FROM sensors ORDER BY days_in_month(id)"),
    (os.environ["DIFF_H1"], "SELECT days_in_month(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT days_in_month(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT to_str(ts, 'yyyy-MM-dd') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_str(s.ts, 'yyyy-MM-dd HH:mm:ss.SSSUUU') FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT to_str(id, 'yyyy-MM-dd') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_str('2020-01-02T03:04:05.123456Z', 'SSS UUU') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_str('2020-01-02T15:07:09.000000Z', 'h:mm a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_str('2020-01-02T00:00:00.000000Z', 'k') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_str(ts, 'EEE MMM') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_str('2019-12-31T00:00:00.000000Z', 'w ww YYYY') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_str(ts, 'yyyy''Q''MM') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_str('2020-03-01T00:00:00.000000Z', 'D') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_str('2020-01-05T00:00:00.000000Z', 'u') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_str('0001-01-01T00:00:00.000000Z', 'G yyyy') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_str(null, 'yyyy') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TO_STR(TS, 'yyyy') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_str(id, 'yyyy-MM-dd') FROM sensors ORDER BY to_str(id, 'yyyy-MM-dd')"),
    (os.environ["DIFF_H1"], "SELECT to_str(ts, 'yyyy-MM-dd') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT to_str(ts, 'yyyy-MM-dd') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month('2020-01-31T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month('2020-02-29T12:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month('2020-02-28T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month('2019-02-28T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month('2020-04-30T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month('2020-04-15T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT IS_END_OF_MONTH(TS) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month(id) FROM sensors ORDER BY is_end_of_month(id)"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT is_end_of_month(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT day_of_week_sunday_first(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT day_of_week_sunday_first(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT day_of_week_sunday_first('2020-01-05T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT day_of_week_sunday_first('2020-01-06T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT day_of_week_sunday_first('2020-01-04T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT day_of_week_sunday_first(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT DAY_OF_WEEK_SUNDAY_FIRST(TS) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT day_of_week_sunday_first(id) FROM sensors ORDER BY day_of_week_sunday_first(id)"),
    (os.environ["DIFF_H1"], "SELECT day_of_week_sunday_first(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT day_of_week_sunday_first(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('-1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('0') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('1_000') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('1L') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('9223372036854775807') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('-9223372036854775808') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TO_TIMESTAMP('1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp(note) FROM sensors ORDER BY to_timestamp(note)"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('1') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('1') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp(s.note, 'yyyy-MM-dd') FROM sensors AS s ORDER BY s.id"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('2020-1-2', 'yyyy-M-d') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('20', 'yy') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('69', 'yy') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('2020-01-02 15:07:09', 'yyyy-MM-dd HH:mm:ss') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('03:04:05.123456', 'HH:mm:ss.SSSUUU') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('Jan 2, 2020', 'MMM d, yyyy') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('January 2, 2020', 'MMMM d, yyyy') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('3 PM', 'h a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('12 PM', 'h a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('12 AM', 'h a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp(note, 'yyyy-MM-dd') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp(null, 'yyyy-MM-dd') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('nope', 'yyyy-MM-dd') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TO_TIMESTAMP('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp(note, 'yyyy-MM-dd') FROM sensors ORDER BY to_timestamp(note, 'yyyy-MM-dd')"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('2020-01-02', 'yyyy-MM-dd') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT to_timestamp('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT extract(year FROM ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT extract(year FROM s.ts) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT extract(year FROM id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT extract(hour FROM ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT extract(dow FROM ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT extract(dow FROM '2020-01-05T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(isodow FROM '2020-01-05T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(doy FROM '2020-03-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(week FROM '2019-12-31T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(isoyear FROM '2019-12-31T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(century FROM '2000-01-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(decade FROM '2008-06-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(millennium FROM '2000-01-01T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(quarter FROM '2020-05-15T00:00:00.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(epoch FROM id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT extract(microseconds FROM '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(milliseconds FROM '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(nanoseconds FROM '2020-01-02T03:04:05.123456Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(year FROM null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract('YEAR' FROM ts) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT EXTRACT(YEAR FROM TS) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT extract(year FROM id) FROM sensors ORDER BY extract(year FROM id)"),
    (os.environ["DIFF_H1"], "SELECT extract(year FROM ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT extract(year FROM ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT to_date('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('2020-1-2', 'yyyy-M-d') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('20', 'yy') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('69', 'yy') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('2020-01-02 15:07:09', 'yyyy-MM-dd HH:mm:ss') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('03:04:05.123', 'HH:mm:ss.SSS') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('03:04:05.123456', 'HH:mm:ss.SSSUUU') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('Jan 2, 2020', 'MMM d, yyyy') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('3 PM', 'h a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('12 AM', 'h a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('U', 'U') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('2020-02-29', 'yyyy-MM-dd') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('2019-02-29', 'yyyy-MM-dd') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date(note, 'yyyy-MM-dd') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_date(s.note, 'yyyy-MM-dd') FROM sensors AS s ORDER BY s.id"),
    (os.environ["DIFF_H1"], "SELECT to_date(location, 'yyyy-MM-dd') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date(null, 'yyyy-MM-dd') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('nope', 'yyyy-MM-dd') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TO_DATE('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_date(note, 'yyyy-MM-dd') FROM sensors ORDER BY to_date(note, 'yyyy-MM-dd')"),
    (os.environ["DIFF_H1"], "SELECT to_date('2020-01-02', 'yyyy-MM-dd') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT to_date('2020-01-02', 'yyyy-MM-dd') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT md5('abc') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT md5(s.tag) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT md5('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT md5(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT md5(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT md5(location) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT md5('β') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT md5('東京') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT MD5('abc') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT md5(note) FROM sensors ORDER BY md5(note)"),
    (os.environ["DIFF_H1"], "SELECT md5(note) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT md5(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT sha1('abc') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha1(s.tag) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT sha1('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha1(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha1(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sha1(location) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha1('β') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha1('東京') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT SHA1('abc') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha1(note) FROM sensors ORDER BY sha1(note)"),
    (os.environ["DIFF_H1"], "SELECT sha1(note) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT sha1(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT sha256('abc') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha256(s.tag) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT sha256('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha256(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha256(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sha256(location) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha256('β') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha256('東京') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT SHA256('abc') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sha256(note) FROM sensors ORDER BY sha256(note)"),
    (os.environ["DIFF_H1"], "SELECT sha256(note) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT sha256(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT sin(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(-0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sin(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sin(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT sin(score) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(flags) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(b) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(code) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(ts) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(day) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin('1.5') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(' 1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin('1.5d') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin('NaN') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT SIN(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT sin(note) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT sin(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT sin(id) FROM sensors ORDER BY sin(id)"),
    (os.environ["DIFF_H1"], "SELECT sin(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT sin(ch) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT cos(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(-0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cos(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cos(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT cos(score) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(flags) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(b) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(code) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(ts) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(day) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos('1.5') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(' 1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos('1.5d') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos('NaN') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT COS(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cos(note) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT cos(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT cos(id) FROM sensors ORDER BY cos(id)"),
    (os.environ["DIFF_H1"], "SELECT cos(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT cos(ch) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT tan(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan(-0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT tan(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT tan(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT tan(score) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan(flags) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan(b) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan(ts) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan(day) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan('1.5') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan(' 1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan('1.5d') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan('NaN') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TAN(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT tan(note) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT tan(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT tan(id) FROM sensors ORDER BY tan(id)"),
    (os.environ["DIFF_H1"], "SELECT tan(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT tan(ch) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT asin(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin(0.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin(-0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin(2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT asin(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT asin(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT asin(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT asin(ts) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin('0.5') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin('1.5d') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin(' 1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin('NaN') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ASIN(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT asin(note) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT asin(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT asin(id) FROM sensors ORDER BY asin(id)"),
    (os.environ["DIFF_H1"], "SELECT asin(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT asin(ch) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT acos(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos(0.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos(-0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos(2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT acos(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT acos(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT acos(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT acos(ts) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos('0.5') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos('1.5d') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos(' 1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos('NaN') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ACOS(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT acos(note) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT acos(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT acos(id) FROM sensors ORDER BY acos(id)"),
    (os.environ["DIFF_H1"], "SELECT acos(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT acos(ch) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT atan(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan(0.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan(-0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan(2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT atan(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT atan(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT atan(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT atan(ts) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan('0.5') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan('1.5d') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan(' 1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan('NaN') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ATAN(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan(note) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT atan(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT atan(id) FROM sensors ORDER BY atan(id)"),
    (os.environ["DIFF_H1"], "SELECT atan(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT atan(ch) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT atan2(0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(0, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(-0.0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(0, -0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(-0.0, -0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(1, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(-1, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(0, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(0.5, 0.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(null, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(1, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(id, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT atan2(reading, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT atan2(s.reading, s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT atan2(ts, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2('0.5', '1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2('1.5d', 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(' 1', 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2('NaN', 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ATAN2(0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(note, 1) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT atan2(id, 1) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT atan2(id, 1) FROM sensors ORDER BY atan2(id, 1)"),
    (os.environ["DIFF_H1"], "SELECT atan2(id, 1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT atan2(ch, 1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT degrees(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(0.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(-0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(3.141592653589793) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(1.5707963267948966) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT degrees(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT degrees(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT degrees(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT degrees(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT degrees(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT degrees(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT degrees('1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees('1.5d') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(' 1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees('NaN') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT DEGREES(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(note) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT degrees(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT degrees(id) FROM sensors ORDER BY degrees(id)"),
    (os.environ["DIFF_H1"], "SELECT degrees(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT degrees(ch) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT radians(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians(0.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians(-0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians(180) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians(90) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians(2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT radians(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT radians(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT radians(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT radians(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT radians(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT radians(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT radians('1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians('1.5d') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians(' 1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians('NaN') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT RADIANS(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT radians(note) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT radians(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT radians(id) FROM sensors ORDER BY radians(id)"),
    (os.environ["DIFF_H1"], "SELECT radians(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT radians(ch) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT cot(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot(-0.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot(0.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot(2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cot(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cot(s.reading) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT cot(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cot(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cot(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cot(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT cot(ts) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot('1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot('1.5d') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot(' 1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot('NaN') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT COT(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT cot(note) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT cot(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT cot(id) FROM sensors ORDER BY cot(id)"),
    (os.environ["DIFF_H1"], "SELECT cot(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT cot(ch) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(2147483647) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(2147483648) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(-2147483648) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(-2147483647) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(1.5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof('A') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof('ab') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(s.ts) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT typeof(json_extract(s.tag, '$')) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT typeof(to_uuid(s.id, s.id)) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT typeof(make_geohash(s.reading, 41.0, 5)) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT typeof(to_char(from_base64(s.tag))) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT typeof(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT typeof(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT TYPEOF(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(id) FROM sensors ORDER BY typeof(id)"),
    (os.environ["DIFF_H1"], "SELECT typeof(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT not(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT not(s.ok) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT not(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT NOT(ok) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT not(ok) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT not(ok) FROM sensors ORDER BY not(ok)"),
    (os.environ["DIFF_H1"], "SELECT not(ok) FROM sensors ORDER BY not(ok) DESC"),
    (os.environ["DIFF_H1"], "SELECT not(ok) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT not(1, ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT not(missing, ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT not(ok, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev(reading) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT stddev(reading) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT stddev(reading) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT STDDEV(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev(reading) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT stddev(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT stddev(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT stddev(reading) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT variance(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT variance(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT variance(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT variance(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT variance(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT variance(reading) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT variance(reading) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT variance(reading) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT VARIANCE(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT variance(reading) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT variance(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT variance(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT variance(reading) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT var_pop(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_pop(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_pop(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_pop(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_pop(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_pop(reading) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT var_pop(reading) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT var_pop(reading) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT VAR_POP(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_pop(reading) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT var_pop(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT var_pop(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT var_pop(reading) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(reading) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(reading) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(reading) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT STDDEV_POP(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(reading) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT stddev_pop(reading) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT ksum(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ksum(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ksum(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ksum(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ksum(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ksum(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ksum(reading) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ksum(reading) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT ksum(reading) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT KSUM(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ksum(reading) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT ksum(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT ksum(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT ksum(reading) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT nsum(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nsum(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nsum(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nsum(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nsum(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nsum(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nsum(reading) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT nsum(reading) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT nsum(reading) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT NSUM(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nsum(reading) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT nsum(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT nsum(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT nsum(reading) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(id) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(id) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(id) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT APPROX_COUNT_DISTINCT(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(id) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(id, 14) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_count_distinct(id, 4) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_agg(note, ',') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_agg(tag, ',') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_agg(location, ',') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_agg(ch, ',') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_agg(note, ',') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT string_agg(note, ',') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT string_agg(note, ',') FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT string_agg(note, ',') FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT STRING_AGG(note, ',') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_agg(note, ',') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT string_agg(note, ',') FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT string_agg(note, '|') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_agg(note, 'β') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_agg(note, '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_agg(note, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(reading, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(b, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(ts, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(flags, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(reading, score) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(reading, score) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(reading, score) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT COVAR_POP(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(reading, score) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(reading, score) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(reading, id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT covar_pop(reading, score) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(reading, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(b, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(ts, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(flags, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(reading, score) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(reading, score) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(reading, score) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT COVAR_SAMP(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(reading, score) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(reading, score) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(reading, id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT covar_samp(reading, score) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT corr(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT corr(reading, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT corr(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT corr(b, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT corr(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT corr(ts, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT corr(day, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT corr(flags, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT corr(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT corr(reading, score) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT corr(reading, score) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT corr(reading, score) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT CORR(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT corr(reading, score) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT corr(reading, score) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT corr(reading, id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT corr(reading, score) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(reading, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(b, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(ts, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(reading, score) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(reading, score) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(reading, score) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT REGR_SLOPE(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(reading, score) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(reading, score) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(reading, id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT regr_slope(reading, score) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(reading, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(b, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(flags, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(reading, score) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(reading, score) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(reading, score) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT REGR_INTERCEPT(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(reading, score) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(reading, score) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(reading, id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT regr_intercept(reading, score) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(reading, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(b, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(ts, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(day, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(flags, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(reading, score) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(reading, score) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(reading, score) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT REGR_R2(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(reading, score) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(reading, score) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(reading, id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT regr_r2(reading, score) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(reading) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(reading) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(reading) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT STDDEV_SAMP(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(reading) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT stddev_samp(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT var_samp(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_samp(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_samp(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_samp(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_samp(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_samp(reading) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT var_samp(reading) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT var_samp(reading) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT VAR_SAMP(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT var_samp(reading) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT var_samp(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT bool_and(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bool_and(ok) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT bool_and(ok) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bool_and(ok) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT BOOL_AND(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bool_and(ok) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT bool_and(ok) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT bool_and(ok) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT bool_or(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bool_or(ok) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT bool_or(ok) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bool_or(ok) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT BOOL_OR(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bool_or(ok) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT bool_or(ok) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT bool_or(ok) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(note) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(id) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(note) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(note) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT FIRST_NOT_NULL(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(note) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT first_not_null(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(note) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(id) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(note) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(note) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT LAST_NOT_NULL(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(note) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT last_not_null(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT bit_and(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_and(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_and(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_and(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_and(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT bit_and(flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_and(b) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_and(code) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_and(ch) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_and(id) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT bit_and(id) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT BIT_AND(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_and(flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT bit_and(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_and(location) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT bit_and(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_and(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_and(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT bit_and(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT bit_or(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_or(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_or(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_or(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_or(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT bit_or(flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_or(b) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_or(code) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_or(ch) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_or(id) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT bit_or(id) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT BIT_OR(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_or(flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT bit_or(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_or(location) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT bit_or(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_or(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_or(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT bit_or(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(b) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(code) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(ch) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(id) FROM sensors WHERE id = NULL"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(id) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT BIT_XOR(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(location) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT bit_xor(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT geomean(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT geomean(reading) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT geomean(reading) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT geomean(score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT geomean(score) FROM sensors WHERE score > 0"),
    (os.environ["DIFF_H1"], "SELECT geomean(flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT geomean(b) FROM sensors WHERE b > 0"),
    (os.environ["DIFF_H1"], "SELECT geomean(id) FROM sensors WHERE id > 0"),
    (os.environ["DIFF_H1"], "SELECT geomean(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT geomean(score) FROM sensors WHERE id = 1 GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT geomean(reading) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT GEOMEAN(reading) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT geomean(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT geomean(reading) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT geomean(score) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT geomean(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT geomean(b) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT skewness(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT skewness(flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT skewness(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness(id) FROM sensors WHERE id > 0"),
    (os.environ["DIFF_H1"], "SELECT skewness(flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT skewness(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT skewness(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT skewness(flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT SKEWNESS(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT mode(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT mode(location) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT mode(location) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT mode(location) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT MODE(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT mode(location) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT mode(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT mode(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT mode(ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT mode(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_median(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_median(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT approx_median(flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT approx_median(flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT approx_median(flags) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT approx_median(flags, 0) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT approx_median(flags, 3) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT approx_median(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_median(reading) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT approx_median(score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT approx_median(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT approx_median(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT approx_median(flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT APPROX_MEDIAN(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.5) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.5) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.25) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.75) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.5) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.5, 0) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.5, 3) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.5, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.5) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(reading, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(reading, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(reading, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(reading, 0.5) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(score, 0.5) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(b, 0.5) FROM sensors WHERE b >= 0"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(code, 0.5) FROM sensors WHERE code > 0"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.5) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(reading, 0.5) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT approx_percentile(flags, 0.5) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT APPROX_PERCENTILE(flags, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT arg_max(location, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(tag, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(ch, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(b, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(code, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(day, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(ts, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(flags, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT ARG_MAX(note, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(reading, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(note, reading) FROM sensors WHERE reading <= 0"),
    (os.environ["DIFF_H1"], "SELECT arg_max(location, location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(id, id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT arg_max(flags, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(flags, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(b, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_max(ch, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(reading, flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT arg_min(reading, flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT arg_min(reading, flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT arg_min(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(b, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(code, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(flags, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(flags, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(id, id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT arg_min(id, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(flags, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(flags, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(b, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(b, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(day, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(ts, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(ch, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(ch, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(location, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(location, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(location, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(reading, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(reading, flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT arg_min(reading, flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT ARG_MIN(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT arg_min(score, id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT arg_min(day, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(note, ',') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(tag, ',') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(location, ',') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(ch, ',') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(note, ',') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(note, ',') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(note, ',') FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(note, ',') FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT STRING_DISTINCT_AGG(note, ',') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(note, ',') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(note, ',') FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(location, ',') FROM sensors GROUP BY note ORDER BY note"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(note, '|') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(note, 'β') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(note, '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(note, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT string_distinct_agg(location, ',') FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(id) FROM sensors WHERE id > 0"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT KURTOSIS_POP(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_pop(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(id) FROM sensors WHERE id > 0"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT SKEWNESS_POP(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_pop(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT vwap(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT vwap(reading, flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT vwap(reading, flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT vwap(reading, flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT vwap(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT vwap(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT vwap(b, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT vwap(code, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT vwap(reading, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT vwap(flags, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT vwap(reading, flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT vwap(reading, flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT VWAP(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT vwap(reading, flags) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT twap(reading, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT twap(reading, ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT twap(reading, ts) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT twap(reading, ts) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT twap(score, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT twap(id, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT twap(b, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT twap(flags, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT twap(reading, ts) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT twap(reading, ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT TWAP(reading, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT sparkline(flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT sparkline(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT sparkline(flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT SPARKLINE(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(flags, 0, 42, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(flags, 0, 100, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(reading, 0, 1.5, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(flags, 0, 42, 10) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(flags, null, null, 3) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT sparkline(flags) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(reading, flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(reading, flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(reading, flags) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(b, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(code, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(flags, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(reading, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(flags, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(score, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(reading, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(reading, flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(reading, flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT WEIGHTED_AVG(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(reading, flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT weighted_avg(reading, flags) FROM sensors WHERE flags = 0"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(reading, flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(reading, flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(reading, flags) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(b, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(code, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(flags, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(reading, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(flags, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(ts, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(reading, flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(reading, flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT WEIGHTED_STDDEV(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev(reading, flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(reading, flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(reading, flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(reading, flags) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(b, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(code, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(flags, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(reading, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(flags, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(ts, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(reading, flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(reading, flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT WEIGHTED_STDDEV_FREQ(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_freq(reading, flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(reading, flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(reading, flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(reading, flags) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(score, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(id, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(b, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(code, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(flags, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(reading, b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(flags, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(ts, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(reading, flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(reading, flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT WEIGHTED_STDDEV_REL(reading, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT weighted_stddev_rel(reading, flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(id) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(note) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(id) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(day) FROM sensors WHERE location = 'madrid'"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(ch) FROM sensors WHERE ch = '1'"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(id) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(ts) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT isOrdered(id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT ISORDERED(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(flags, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(flags, 0.5) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(flags, 0.5) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(flags, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(flags, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(flags, 0.5) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(reading, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(reading, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(reading, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(score, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(id, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(b, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(code, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(day, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(ts, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(flags, 0.5) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(reading, 0.5) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT percentile_disc(flags, 0.5) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT PERCENTILE_DISC(flags, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(flags, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(flags, 0.25) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(flags, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(flags, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(flags, 0.5) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(flags, 0.5) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(reading, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(reading, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(reading, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(score, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(id, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(b, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(code, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(flags, 0.5) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(reading, 0.5) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT percentile_cont(flags, 0.5) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT PERCENTILE_CONT(flags, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(id) FROM sensors WHERE id > 0"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT skewness_samp(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT SKEWNESS_SAMP(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(flags, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(flags, 0.25) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(flags, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(flags, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(flags, 0.5) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(flags, 0.5) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(reading, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(reading, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(reading, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(score, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(id, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(b, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(code, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(flags, 0.5) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(reading, 0.5) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT quantile_cont(flags, 0.5) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT QUANTILE_CONT(flags, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(flags, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(flags, 0.5) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(flags, 0.5) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(flags, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(flags, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(flags, 0.5) FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(reading, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(reading, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(reading, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(score, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(id, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(b, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(code, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(day, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(ts, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(flags, 0.5) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(reading, 0.5) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT quantile_disc(flags, 0.5) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT QUANTILE_DISC(flags, 0.5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT glob(note, 'a*') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT glob(note, 'a*') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT glob(note, 'a*') FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT glob(note, 'z*') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT glob(note, '*') FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT glob(note, '?lpha') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT glob(note, 'β*') FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT glob(note, '[a-z]*') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT glob(tag, 'v*') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT glob(location, 'ma*') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT glob(ch, 'A') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT glob('alpha', 'a*') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT GLOB(note, 'a*') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT glob(note, 'a*') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT glob(note, 'a*') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, 'A%') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, 'A%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, 'A%') FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, 'Z%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, '') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, null) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, '%') FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, '_') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, 'A_PHA') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ilike(tag, 'v%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ilike(location, 'M%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ilike(ch, 'a') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ilike('Alpha', 'a%') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, 'Β%') FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, 'a\\%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ILIKE(note, 'A%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, 'A%') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT ilike(note, 'A%') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT like(note, 'a%') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT like(note, 'a%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT like(note, 'A%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT like(note, 'a%') FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT like(note, '') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT like(note, null) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT like(note, '%') FROM sensors WHERE note = ''"),
    (os.environ["DIFF_H1"], "SELECT like(note, '_') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT like(note, 'a_pha') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT like(tag, 'v%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT like(location, 'ma%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT like(ch, 'A') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT like('Alpha', 'a%') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT like(note, 'β%') FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT like(note, 'a\\%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT LIKE(note, 'a%') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT like(note, 'a%') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT like(note, 'a%') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT switch(id, 1, 'one', 'other') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT switch(id, 1, 'one', 'other') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT switch(id, 1, 'one') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT switch(id, 1, 'one', 2, 'two', 'other') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT switch(note, 'alpha', 7, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT switch(location, 'madrid', 'es', 'other') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT SWITCH(id, 1, 'one', 'other') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT switch(id, 1, 'one', 'other') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT switch(id, 1, 'one', 'other') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT bar(flags, 0, 42, 4) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bar(reading, 0, 2, 4) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT bar(reading, 0, 2, 4) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT bar(flags, 0, 42, 4) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT bar(flags, 5, 5, 4) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT bar(flags, 0, 42, 0) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT BAR(flags, 0, 42, 4) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT bar(flags, 0, 42, 4) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT bar(flags, 0, 42, 4) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT haversine_dist_deg(reading, score, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT haversine_dist_deg(reading, score, ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT haversine_dist_deg(reading, score, ts) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT HAVERSINE_DIST_DEG(reading, score, ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT haversine_dist_deg(reading, score, ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT timestamp_sequence(0, 1000000) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT timestamp_sequence(0, 1000000) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_sequence(0, 1000000) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT timestamp_sequence(1000000, -1000000) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT timestamp_sequence(ts, 1000) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT timestamp_sequence(0, null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT timestamp_sequence(null, 1000) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT TIMESTAMP_SEQUENCE(0, 1000) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_sequence(0, 1000000) FROM sensors LIMIT -1"),
    (os.environ["DIFF_H1"], "SELECT timestamp_sequence(0, 1000000) FROM sensors ORDER BY id"),
    (os.environ["DIFF_H1"], "SELECT timestamp_sequence(0, 1000000) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT mid(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT mid(s.reading, s.score) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT mid(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT mid(reading, score) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT mid(reading, score) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT mid(flags, id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT MID(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT mid(reading, score) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT spread(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT spread(s.reading, s.score) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT spread(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT spread(reading, score) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT spread(reading, score) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT spread(flags, id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT SPREAD(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT spread(reading, score) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT spread_bps(reading, score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT spread_bps(s.reading, s.score) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT spread_bps(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT spread_bps(reading, score) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT spread_bps(reading, score) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT spread_bps(flags, id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT SPREAD_BPS(reading, score) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT spread_bps(reading, score) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT wmid(flags, reading, score, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT wmid(s.id, s.reading, s.score, s.id) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT wmid(flags, reading, score, id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT wmid(flags, reading, score, id) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT wmid(flags, reading, score, id) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT WMID(flags, reading, score, id) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT wmid(flags, reading, score, id) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT between(id, 1, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id NOT BETWEEN NULL AND 2"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id BETWEEN NULL AND 2"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors WHERE id BETWEEN 2 AND 1"),
    (os.environ["DIFF_H1"], "SELECT s.id FROM sensors AS s WHERE s.id BETWEEN 1 AND 2 LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT s.id FROM sensors AS s WHERE s.id NOT BETWEEN 1 AND 2 ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT s.id FROM sensors AS s WHERE s.id BETWEEN 1 AND 2 ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT between(s.id, 1, 2) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT s.id, s.id BETWEEN 1 AND 2 FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT s.id BETWEEN 1 AND 2 FROM sensors AS s ORDER BY s.id"),
    (os.environ["DIFF_H1"], "SELECT s.id NOT BETWEEN 1 AND 2 FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT s.id BETWEEN 1 AND 2 FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT between(id, 1, 2) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT between(id, 1, 2) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT between(id, 1, 2) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT between(id, 2, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT between(ts, ts, ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT between(day, day, day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT between(id, null, 2) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT between(id, 1, 2) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id in (1, -1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT s.id IN (1, 2) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT id in (1, -1) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id in (1, -1) FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT id in (1, -1) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT note in ('alpha', '') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT location in ('madrid', '東京') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading in (1.5, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id in (1, -1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id = 1 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT s.id = 1 FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT id = 1 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id = 1 FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT id = 1 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id = null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note = 'alpha' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note = '' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading = 0 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id = 1 FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id <> 1 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id <> 1 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id <> 1 FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT id <> 1 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id <> null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note <> 'alpha' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note <> '' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading <> 0 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id != 1 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id <> 1 FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id < 1 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id < 1 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id < 1 FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT id < 1 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id < null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading < 0 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note < 'alpha' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id < 1 FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id > 1 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id > 1 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id > 1 FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT id > 1 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id > null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading > 0 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note > 'alpha' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id > 1 FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id >= 1 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id >= 1 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id >= 1 FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT id >= 1 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id >= null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading >= 0 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note >= 'alpha' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id >= 1 FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id <= 1 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id <= 1 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id <= 1 FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT id <= 1 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id <= null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading <= 0 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note <= 'alpha' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id <= 1 FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id + 1 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT s.id + 1 FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT id + 1 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id + 1 FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT id + 1 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id + null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading + 0 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags + 1 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id + 1 FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id - 1 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id - 1 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id - 1 FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT id - 1 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id - null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading - 0 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags - 1 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id - 1 FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id * 2 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id * 2 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id * 2 FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT id * 2 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id * null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading * 0 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags * 2 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id * 2 FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id / 2 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id / 2 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id / 2 FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT id / 2 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id / null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id / 0 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading / 2 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags / 2 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id / 2 FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT id % 2 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id % 2 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id % 2 FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT id % 2 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id % null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id % 0 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading % 2 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags % 2 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id % 2 FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT -id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT -s.id FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT -id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT -id FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT -id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT -reading FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT -flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT -score FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT -b FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT -code FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT -id FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT ~id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ~s.id FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT ~id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ~id FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT ~id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT ~flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ~b FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ~code FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ~day FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ~ts FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ~location FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ~id FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT ok and ok FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ok and ok FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ok and ok FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT ok and false FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT s.ok AND false FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT ok and null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ok and true FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ok or ok FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ok or ok FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT ok or ok FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT ok or ok FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT ok or false FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ok or null FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ok or true FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id + id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id + id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id + id FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT id + id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT reading + reading FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags + flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id + flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id - id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id - id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id - id FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT id - id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT reading - reading FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags - flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id - flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags - id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id * id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id * id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id * id FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT id * id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT reading * reading FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags * flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id * flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags * id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id / id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id / id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id / id FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT id / id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT reading / reading FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags / flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id / flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags / id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id % id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id % id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id % id FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT id % id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT reading % reading FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags % flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id % flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags % id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id || note FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id || note FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id || note FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT id || note FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT note || note FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note || location FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id || id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT not ok FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT not ok FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT not ok FROM sensors WHERE id = 2"),
    (os.environ["DIFF_H1"], "SELECT not ok FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id IS NULL FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id IS NULL FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id IS NULL FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT note IS NULL FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ok IS NULL FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading IS NULL FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id IS NOT NULL FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id IS NOT NULL FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id IS NOT NULL FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT note IS NOT NULL FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ok IS NOT NULL FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading IS NOT NULL FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id BETWEEN 1 AND 2 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id BETWEEN 1 AND 2 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id BETWEEN 1 AND 2 FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT id BETWEEN 1 AND 2 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT flags BETWEEN 0 AND 10 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id BETWEEN id AND id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id NOT BETWEEN 1 AND 2 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id NOT BETWEEN 1 AND 2 FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id NOT BETWEEN 1 AND 2 FROM sensors WHERE id = -1"),
    (os.environ["DIFF_H1"], "SELECT id NOT BETWEEN 1 AND 2 FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT flags NOT BETWEEN 0 AND 10 FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id NOT BETWEEN id AND id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note LIKE 'a%' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note LIKE 'a%' FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT note LIKE 'a%' FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT note LIKE '%eta' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT location LIKE 'mad%' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note NOT LIKE 'a%' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note NOT LIKE 'a%' FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT note NOT LIKE 'a%' FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT note NOT LIKE '%eta' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT location NOT LIKE 'mad%' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note ILIKE 'A%' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note ILIKE 'A%' FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT note ILIKE 'A%' FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT note ILIKE '%ETA' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT location ILIKE 'MAD%' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note NOT ILIKE 'A%' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note NOT ILIKE 'A%' FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT note NOT ILIKE 'A%' FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT note NOT ILIKE '%ETA' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT location NOT ILIKE 'MAD%' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note ~ 'a.*' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note ~ 'a.*' FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT note ~ 'a.*' FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT note ~ '.*eta' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT location ~ 'mad.*' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note !~ 'a.*' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note !~ 'a.*' FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT note !~ 'a.*' FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT note !~ '.*eta' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT location !~ 'mad.*' FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id & id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id & id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id & id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id & flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags & id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id | id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id | id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id | id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id | flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags | id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id ^ id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id ^ id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id ^ id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id ^ flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags ^ id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id = id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id = id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id = id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id = flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags = id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note = note FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id <> id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id <> id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id <> id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id <> flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags <> id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note <> note FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id < id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id < id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id < id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id < flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags < id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note < note FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id > id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id > id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id > id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id > flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags > id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note > note FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id >= id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id >= id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id >= id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id >= flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags >= id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note >= note FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id <= id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id <= id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id <= id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id <= flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags <= id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note <= note FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id != id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id != id FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id != id FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT id != flags FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags != id FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note != note FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::string FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::string FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id::string FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT flags::string FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::string FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::long FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT s.id::long FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT id::long FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id::long FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT flags::long FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::long FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::int FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::int FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id::int FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT flags::int FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::int FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::double FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::double FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id::double FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT flags::double FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::double FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading::double FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::float FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::FLOAT FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::float FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id::float FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT flags::float FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::float FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT reading::float FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT score::float FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::boolean FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::BOOLEAN FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::boolean FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id::boolean FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT ok::boolean FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags::boolean FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::boolean FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::byte FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::BYTE FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::byte FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id::byte FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT flags::byte FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::byte FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT b::byte FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::short FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::SHORT FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::short FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id::short FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT flags::short FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::short FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT code::short FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::char FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::CHAR FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::char FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id::char FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT ch::char FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::char FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT location::symbol FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT location::SYMBOL FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT location::symbol FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT location::symbol FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT note::symbol FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::symbol FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ch::symbol FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::varchar FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::VARCHAR FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::varchar FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT note::varchar FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT location::varchar FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::varchar FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ch::varchar FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT tag::varchar FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::date FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::DATE FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::date FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id::date FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT day::date FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT ts::date FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::date FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags::date FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::timestamp FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::TIMESTAMP FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT id::timestamp FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT id::timestamp FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT ts::timestamp FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT day::timestamp FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT note::timestamp FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT flags::timestamp FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(id) FROM sensors WHERE id > 0"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT KURTOSIS_SAMP(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis_samp(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(flags) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(flags) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(score) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(b) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(id) FROM sensors WHERE id > 0"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(flags) FROM sensors WHERE flags > 0"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(flags) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(reading) FROM sensors GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(flags) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT KURTOSIS(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT kurtosis(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nanos(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nanos(day) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nanos(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nanos(flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT nanos(ts) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT nanos(ts) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT nanos(ts) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT NANOS(ts) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_utc(ts, 'UTC') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT TO_UTC(ts, 'UTC') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_utc(ts, 'Europe/Madrid') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_utc(ts, 'Europe/Madrid') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT to_utc(ts, 'America/New_York') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_utc(day, 'UTC') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_utc(day, 'Europe/Madrid') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_utc(id, 'UTC') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_utc(flags, 'UTC') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_utc(ts, 'UTC') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT to_utc(ts, 'UTC') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT to_timezone(ts, 'UTC') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT TO_TIMEZONE(ts, 'UTC') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timezone(ts, 'Europe/Madrid') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timezone(ts, 'Europe/Madrid') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT to_timezone(ts, 'America/New_York') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timezone(day, 'UTC') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timezone(day, 'Europe/Madrid') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timezone(day, 'America/New_York') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timezone(id, 'UTC') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timezone(flags, 'UTC') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_timezone(ts, 'UTC') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT to_timezone(ts, 'UTC') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date('2020-01-02') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TO_PG_DATE('2020-01-02') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date('1970-01-01') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date('1969-12-31') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date('2020-06-15') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date('2020-01-02 03:04:05') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date('2020-01-02T03:04:05.000000Z') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date('nope') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date(ch) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date(tag) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date(note) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date(note) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT to_pg_date(note) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT current_schema() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT CURRENT_SCHEMA() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT current_schema() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT current_schema() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT current_schema() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT current_database() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT CURRENT_DATABASE() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT current_database() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT current_database() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT current_database() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT current_user() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT CURRENT_USER() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT current_user() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT current_user() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT current_user() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT session_user() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT SESSION_USER() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT session_user() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT session_user() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT session_user() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT current_catalog() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT CURRENT_CATALOG() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT current_catalog() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT current_catalog() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT current_catalog() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT version() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT VERSION() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT version() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT version() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT version() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT pg_is_in_recovery() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT PG_IS_IN_RECOVERY() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_is_in_recovery() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_is_in_recovery() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_is_in_recovery() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT format_type(20, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT format_type(s.flags, s.flags) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT FORMAT_TYPE(20, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT format_type(1114, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT format_type(flags, 0) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT format_type(note, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT format_type(b, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT format_type(code, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT format_type(ch, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT format_type(location, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT format_type(tag, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT format_type(0, flags) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT format_type(0, note) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT format_type(0, b) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT format_type(0, tag) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT format_type(null, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT format_type(20, 0) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT format_type(20, 0) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT regexp_replace(note, 'a', 'b') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regexp_replace(s.note, 'a', 'A') FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT REGEXP_REPLACE(note, 'a', 'b') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regexp_replace(note, 'a', 'b') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT regexp_replace(note, 'a', 'b') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT regexp_replace(note, 'a', 'b') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT regexp_replace(null, 'a', 'b') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT regexp_replace(note, null, 'b') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regexp_replace(note, 'a', null) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT regexp_replace('alpha', 'a', 'b') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT current_setting('server_version') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT CURRENT_SETTING('server_version') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT current_setting('server_version') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT current_setting('server_version') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT current_setting('server_version') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT current_setting(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT current_setting('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT current_setting('cairo.wal.enabled.default') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT current_setting('http.bind.to') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT current_setting('server_version_num') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT PG_GET_PARTKEYDEF(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(1) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(1) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(flags) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(b) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(code) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(ch) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(location) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(tag) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef('alpha') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_partkeydef(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT PG_GET_EXPR(note, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, 1) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, 1) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, 1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, flags) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr('alpha', 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(null, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(null, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(location, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(tag, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(ch, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, b) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, code) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, 1, true) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, 1, false) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, 1, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_get_expr(note, 1, ok) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT netmask('192.168.1.1/24') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask(s.tag) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT netmask('10.0.0.1/8') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('1.2.3.4/16') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('1.2.3.4/1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('1.2.3.4/7') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('1.2.3.4/31') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('192.168.1.1/32') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('192.168.1.1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('255.255.255.0') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('nope') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('192.168.1.1/0') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('192.168.1.1/33') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('192.168.1.1/-1') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('192.168.1.1/24 ') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask(' 192.168.1.1/24') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT NETMASK('192.168.1.1/24') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('192.168.1.1/24') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT netmask('192.168.1.1/24') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT netmask('192.168.1.1/24') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT netmask(note) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT netmask(location) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(0, 0, 0, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(s.flags, s.flags, s.flags, s.flags) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(0, 0, 0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(41.0, 2.0, 40.0, -3.0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT GEO_DISTANCE_METERS(0, 0, 0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(0, 0, 0, 1) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(0, 0, 0, 1) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(0, 0, 0, 1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(reading, reading, reading, reading) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(id, id, id, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(null, 0, 0, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(0, null, 0, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(0, score, 0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(0, 0, 0, flags) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(0, b, 0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_distance_meters(score, 0, score, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(0, 0, 0, 1, 200000) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(s.id, s.id, s.id, s.id, s.id) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(0, 0, 0, 1, 100000) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(0, 0, 0, 1, 111320) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(0, 0, 0, 0, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(41.0, 2.0, 40.0, -3.0, 500000) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(41.0, 2.0, 40.0, -3.0, 400000) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT GEO_WITHIN_RADIUS_LATLON(0, 0, 0, 1, 200000) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(0, 0, 0, 1, 200000) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(0, 0, 0, 1, 200000) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(0, 0, 0, 1, 200000) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(reading, reading, reading, reading, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(null, 0, 0, 1, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(0, score, 0, 1, 30000) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT geo_within_radius_latlon(0, score, 0, 1, 20000) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_radius(0, 0, 3, 4, 5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_radius(s.id, s.id, s.id, s.id, s.id) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT within_radius(0, 0, 3, 4, 4) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_radius(0, 0, 0, 0, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_radius(0, 0, 3, 4, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_radius(null, 0, 0, 0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_radius(reading, reading, reading, reading, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT within_radius(id, id, id, id, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT WITHIN_RADIUS(0, 0, 3, 4, 5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_radius(0, 0, 3, 4, 5) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT within_radius(0, 0, 3, 4, 5) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT within_radius(0, 0, 3, 4, 5) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT within_radius(0, score, 0, 1, 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_box(0, 0, -1, -1, 1, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_box(s.id, s.id, s.id, s.id, s.id, s.id) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT within_box(2, 0, -1, -1, 1, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_box(1, 1, -1, -1, 1, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_box(0, 0, 0, 0, 0, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_box(null, 0, -1, -1, 1, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_box(reading, reading, -1, -1, 1, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT WITHIN_BOX(0, 0, -1, -1, 1, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT within_box(0, 0, -1, -1, 1, 1) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT within_box(0, 0, -1, -1, 1, 1) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT within_box(0, 0, -1, -1, 1, 1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT within_box(0, score, -1, -2, 1, 2) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT within_box(id, id, 0, 0, 1, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(2.0, 41.0, 20) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(s.reading, s.reading, 5) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0, 0, 5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0, 0, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0, 0, 10) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0, 0, 25) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0, 0, 60) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0.0, 0.0, 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0.0, 0.0, 3) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0.0, 0.0, 4) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0.0, 0.0, 6) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(2.0, 41.0, 15) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(2.0, 41.0, 16) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(-180, -90, 10) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(180, 90, 10) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(null, 0, 5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0, null, 5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(reading, reading, 5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT MAKE_GEOHASH(2.0, 41.0, 20) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(2.0, 41.0, 20) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(2.0, 41.0, 20) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(2.0, 41.0, 20) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(-3.0, 40.0, 20) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(2, 41, 20) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash('2', '41', 5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0, 0, '5') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0, score, 5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(id, 0, 5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(reading, 0, 20) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(flags, 0.0, 5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(ts, 0, 5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(0, ts, 5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(200.0, reading, 5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(reading, 100, 5) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT make_geohash(-0.0, 0, 5) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(make_geohash(2.0, 41.0, 20)) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(1, 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(s.id, s.id) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(0, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(-1, -1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(null, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(1, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(null, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TO_UUID(1, 2) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(id, 0) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(id, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(flags, id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_uuid('1', '2') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(1, 2) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(1, 2) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(1, 2) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(256, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(-2, 3) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(b, code) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_uuid(ts, 0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(to_uuid(1, 2)) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":1}', '$.a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":\"beta\"}', '$.a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":null}', '$.a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":true}', '$.a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"n\":-2}', '$.n') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":{\"b\":3}}', '$.a.b') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('[10,20]', '$[1]') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":1}', '$.missing') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract(null, '$.a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":1}', null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT JSON_EXTRACT('{\"a\":1}', '$.a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract(note, '$.a') FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":1}', '$.a') FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":1}', '$.a') FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":1}', '$.a') FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":1.5}', '$.a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"héllo\":\"東京\"}', '$.héllo') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('', '$.a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('not json', '$.a') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract(tag, '$') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract(s.tag, '$') FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT json_extract('123abc', '$') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(json_extract('{\"a\":1}', '$.a')) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT json_extract('{\"a\":1}', '$.a', 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT to_char(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_char(from_base64('YWI=')) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT TO_CHAR(from_base64('YQ==')) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_char(from_base64('')) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_char(from_base64(null)) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_char(from_base64('YWI')) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT to_char(from_base64('YWI=')) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT to_char(from_base64(s.tag)) FROM sensors AS s WHERE s.id = 1"),
    (os.environ["DIFF_H1"], "SELECT to_char(from_base64('YWI=')) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT to_char(from_base64('YWI=')) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT to_char(from_base64('MDEyMzQ1Njc4OWFiY2RlZg==')) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(to_char(from_base64('YWI='))) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.version() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.VERSION() FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.version() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.version() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.version() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(pg_catalog.version()) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_userbyid(1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_userbyid(s.flags) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_userbyid(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_userbyid(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_userbyid(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.PG_GET_USERBYID(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_userbyid('2') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_userbyid(note) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_userbyid(1) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_userbyid(1) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_userbyid(1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(pg_catalog.pg_get_userbyid(1)) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_table_is_visible(1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_table_is_visible(s.flags) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_table_is_visible(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_table_is_visible(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_table_is_visible(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.PG_TABLE_IS_VISIBLE(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_table_is_visible('2') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_table_is_visible(note) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_table_is_visible(1) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_table_is_visible(1) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_table_is_visible(1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(pg_catalog.pg_table_is_visible(1)) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(s.id) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age('2') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(note) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(id) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(flags) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(ts) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(day) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.AGE(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(1) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(1) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.age(1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(pg_catalog.age(1)) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.current_schema() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.CURRENT_SCHEMA() FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.current_schema() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.current_schema() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.current_schema() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(pg_catalog.current_schema()) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.current_database() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.CURRENT_DATABASE() FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.current_database() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.current_database() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.current_database() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(pg_catalog.current_database()) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_is_in_recovery() FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.PG_IS_IN_RECOVERY() FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_is_in_recovery() FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_is_in_recovery() FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_is_in_recovery() FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(pg_catalog.pg_is_in_recovery()) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_partkeydef(1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_partkeydef(s.flags) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_partkeydef(0) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_partkeydef(null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_partkeydef(-1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.PG_GET_PARTKEYDEF(1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_partkeydef('2') FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_partkeydef(note) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_partkeydef(1) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_partkeydef(1) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_partkeydef(1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(pg_catalog.pg_get_partkeydef(1)) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr(note, 1) FROM sensors"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr(s.note, s.flags) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr(s.note, s.flags, s.ok) FROM sensors AS s ORDER BY s.ts"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.PG_GET_EXPR(note, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr(note, 1) FROM sensors WHERE id = 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr(note, 1) FROM sensors WHERE id > 100"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr(note, 1) FROM sensors LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr('alpha', 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr(null, 1) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr(note, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr(note, 1, true) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr(note, 1, false) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT pg_catalog.pg_get_expr(note, 1, null) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT typeof(pg_catalog.pg_get_expr(note, 1)) FROM sensors LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT x FROM long_sequence(4)"),
    (os.environ["DIFF_H1"], "SELECT x FROM long_sequence(1)"),
    (os.environ["DIFF_H1"], "SELECT x FROM long_sequence(0)"),
    (os.environ["DIFF_H1"], "SELECT x FROM long_sequence(-1)"),
    (os.environ["DIFF_H1"], "SELECT x FROM long_sequence(null)"),
    (os.environ["DIFF_H1"], "SELECT x FROM LONG_SEQUENCE(2)"),
    (os.environ["DIFF_H1"], "SELECT x FROM long_sequence('2')"),
    (os.environ["DIFF_H1"], "SELECT x FROM long_sequence(4) WHERE x > 2"),
    (os.environ["DIFF_H1"], "SELECT x FROM long_sequence(4) WHERE x > 100"),
    (os.environ["DIFF_H1"], "SELECT x FROM long_sequence(4) LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT x FROM long_sequence(4) LIMIT 2"),
    (os.environ["DIFF_H1"], "SELECT x FROM long_sequence(4) LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(x) FROM long_sequence(1)"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series(1, 4)"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series(1, 1)"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series(4, 1)"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series(1, 4, 2)"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series(1, 3, -1)"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series(0, 2)"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series(-2, 1)"),
    (os.environ["DIFF_H1"], "SELECT * FROM GENERATE_SERIES(1, 2)"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('1', '3')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series(1.5, 3)"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series(1, 4) WHERE generate_series > 2"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series(1, 4) LIMIT 1"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series(1, 4) LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(generate_series) FROM generate_series(1, 1)"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:02.000000Z', '1s')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01', '2020-01-03', '1d')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.000000Z', '1s')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01T00:00:02.000000Z', '2020-01-01T00:00:00.000000Z', '1s')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:02.000000Z', '2s') LIMIT 0"),
    (os.environ["DIFF_H1"], "SELECT typeof(generate_series) FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.000000Z', '1s')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T02:00:00.000000Z', '1h')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:02:00.000000Z', '1m')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01', '2020-01-15', '1w')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-31', '2020-04-30', '1M')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-31', '2020-03-31', '1M')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01', '2022-01-01', '1y')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.002000Z', '1T')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.000002Z', '1U')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T02:00:00.000000Z', '1H')"),
    (os.environ["DIFF_H1"], "SELECT * FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.000003Z', '1000n')"),
    (os.environ["DIFF_H1"], "SELECT typeof(generate_series) FROM generate_series('2020-01-01T00:00:00.000000Z', '2020-01-01T00:00:00.000003Z', '1000n')"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id FROM sensors a JOIN sensors b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id FROM sensors a INNER JOIN sensors b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.note FROM sensors a JOIN sensors b ON a.id = b.id WHERE a.id = 1"),
    (os.environ["DIFF_H1"], "SELECT a.location, b.id FROM sensors a JOIN sensors b ON a.location = b.location"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id FROM sensors a JOIN days b ON a.location = b.location"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id FROM sensors a JOIN days b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.note FROM sensors a JOIN days b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id FROM sensors a LEFT JOIN days b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.note FROM sensors a LEFT JOIN days b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id FROM sensors a LEFT JOIN sensors b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id FROM sensors a RIGHT JOIN days b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.note FROM sensors a RIGHT JOIN days b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id FROM sensors a FULL JOIN days b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.note FROM sensors a FULL JOIN days b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id FROM sensors a CROSS JOIN days b"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id, c.id FROM sensors a JOIN days b ON a.id = b.id JOIN sensors c ON a.id = c.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.note, c.id FROM sensors a JOIN days b ON a.id = b.id JOIN sensors c ON a.id = c.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id FROM sensors a JOIN days b ON a.id = b.id ORDER BY a.id"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.note FROM sensors a JOIN days b ON a.id = b.id ORDER BY b.note"),
    (os.environ["DIFF_H1"], "SELECT a.id, b.id FROM sensors AS a JOIN days AS b ON a.id = b.id"),
    (os.environ["DIFF_H1"], "SELECT s.id FROM sensors AS s WHERE s.id = 1"),
    (os.environ["DIFF_H1"], "SELECT id FROM sensors AS s ORDER BY s.id"),
    (os.environ["DIFF_H1"], "SELECT location, count() FROM sensors AS s GROUP BY s.location ORDER BY location"),
    (os.environ["DIFF_H1"], "SELECT s.location, count() FROM sensors AS s GROUP BY s.location ORDER BY s.location"),
    (os.environ["DIFF_H1"], "SELECT length(s.note) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT lower(s.note) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT upper(s.location) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT concat(s.note, s.location) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT left(s.note, 1) FROM sensors AS s"),
    (os.environ["DIFF_H1"], "SELECT substring(s.note, 1, 1) FROM sensors AS s"),
    (os.environ["DIFF_H2"], "SELECT * FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT id, note FROM days WHERE location = 'madrid' ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT id FROM days WHERE id = NULL"),
    (os.environ["DIFF_H2"], "SELECT note FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT id FROM days ORDER BY ts LIMIT 2"),
    (os.environ["DIFF_H2"], "SELECT id, note FROM days WHERE location = 'madrid' ORDER BY ts LIMIT 1"),
    (os.environ["DIFF_H2"], "SELECT note FROM days ORDER BY ts LIMIT 3"),
    (os.environ["DIFF_H2"], "SELECT id FROM days ORDER BY ts LIMIT -2"),
    (os.environ["DIFF_H2"], "SELECT id FROM days ORDER BY ts LIMIT 1, 3"),
    (os.environ["DIFF_H2"], "SELECT id FROM days ORDER BY ts LIMIT -4, -2"),
    (os.environ["DIFF_H2"], "SELECT id, note FROM days WHERE location = 'madrid' ORDER BY ts LIMIT 0, 1"),
    (os.environ["DIFF_H2"], "SELECT id FROM days ORDER BY ts DESC"),
    (os.environ["DIFF_H2"], "SELECT id, note FROM days WHERE location = 'madrid' ORDER BY ts DESC"),
    (os.environ["DIFF_H2"], "SELECT id FROM days ORDER BY id DESC"),
    (os.environ["DIFF_H2"], "SELECT note FROM days ORDER BY note DESC"),
    (os.environ["DIFF_H2"], "SELECT id FROM days ORDER BY location, ts DESC"),
    (os.environ["DIFF_H2"], "SELECT id FROM days ORDER BY location DESC, id"),
    (os.environ["DIFF_H2"], "SELECT id, note FROM days WHERE location = 'madrid' ORDER BY note DESC, id"),
    (os.environ["DIFF_H2"], "SELECT count() FROM days"),
    (os.environ["DIFF_H2"], "SELECT count(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT count(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT count(location) FROM days WHERE location = 'madrid'"),
    (os.environ["DIFF_H2"], "SELECT id, count() FROM days GROUP BY id ORDER BY id"),
    (os.environ["DIFF_H2"], "SELECT location, count() FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT location, count(id) FROM days WHERE location = 'madrid' GROUP BY location"),
    (os.environ["DIFF_H2"], "SELECT id, count() FROM days WHERE id = NULL GROUP BY id"),
    (os.environ["DIFF_H2"], "SELECT min(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT min(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT max(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT min(id) FROM days WHERE id = NULL"),
    (os.environ["DIFF_H2"], "SELECT location, min(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT location, max(note) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT sum(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT sum(ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT sum(location) FROM days"),
    (os.environ["DIFF_H2"], "SELECT sum(id) FROM days WHERE id = NULL"),
    (os.environ["DIFF_H2"], "SELECT location, sum(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT avg(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT avg(id) FROM days WHERE id = NULL"),
    (os.environ["DIFF_H2"], "SELECT avg(ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT location, avg(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT location, avg(id) FROM days GROUP BY location ORDER BY avg(id)"),
    (os.environ["DIFF_H2"], "SELECT first(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT last(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT first(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT last(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT first(ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT last(ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT first(id) FROM days WHERE id = NULL"),
    (os.environ["DIFF_H2"], "SELECT location, first(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT location, last(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT location, last(note) FROM days GROUP BY location ORDER BY last(note)"),
    (os.environ["DIFF_H2"], "SELECT count_distinct(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT count_distinct(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT count_distinct(location) FROM days"),
    (os.environ["DIFF_H2"], "SELECT count_distinct(id) FROM days WHERE id = NULL"),
    (os.environ["DIFF_H2"], "SELECT location, count_distinct(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT location, count_distinct(note) FROM days GROUP BY location ORDER BY count_distinct(note)"),
    (os.environ["DIFF_H2"], "SELECT concat(note, location) FROM days"),
    (os.environ["DIFF_H2"], "SELECT concat(location, note) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT length(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT length(location) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT lower(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT lower(location) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT upper(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT upper(location) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT left(note, 2) FROM days"),
    (os.environ["DIFF_H2"], "SELECT right(note, 2) FROM days"),
    (os.environ["DIFF_H2"], "SELECT left(location, 3) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT substring(note, 2, 4) FROM days"),
    (os.environ["DIFF_H2"], "SELECT substring(note, -1, 4) FROM days"),
    (os.environ["DIFF_H2"], "SELECT substring(location, 2, 3) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT trim(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT trim(location) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT ltrim(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT rtrim(location) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT replace(note, 'a', 'X') FROM days"),
    (os.environ["DIFF_H2"], "SELECT replace(location, 'a', 'A') FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT starts_with(note, 'al') FROM days"),
    (os.environ["DIFF_H2"], "SELECT starts_with(location, 'mad') FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT strpos(note, 'a') FROM days"),
    (os.environ["DIFF_H2"], "SELECT strpos(location, 'id') FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT split_part(note, 'a', 1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT split_part(location, 'a', 2) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT to_lowercase(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT to_uppercase(note) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT to_lowercase(location) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT rpad(location, 8, '.') FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT quote_ident(location) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT quote_ident(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT length_bytes(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT size_pretty(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT abs(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT round(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT floor(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT ceil(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT sign(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT sqrt(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT power(id, 2) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT ln(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT log(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT exp(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT pi() FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT greatest(id, 2) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT least(id, 2) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT round_down(id, 0) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT round_up(id, 0) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT round_half_even(id, 0) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT coalesce(note, 'x') FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT coalesce(id, 0) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT nullif(note, 'x') FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT nullif(id, 2) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT cast(id AS INT) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT cast(note AS STRING) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT dateadd('d', 1, ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT datediff('d', ts, '2020-01-05T00:00:00.000000Z') FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT year(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT month(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT day(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT hour(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT minute(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT second(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT millis(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT micros(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT day_of_week(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT week_of_year(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT date_trunc('hour', ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT timestamp_floor('h', ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT timestamp_ceil('h', ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT is_leap_year(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT days_in_month(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT to_str(ts, 'yyyy-MM-dd') FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT is_end_of_month(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT day_of_week_sunday_first(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT to_timestamp(note) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT to_timestamp(note, 'yyyy-MM-dd') FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT extract(day FROM ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT to_date(note, 'yyyy-MM-dd') FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT md5(note) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT sha1(note) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT sha256(note) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT sin(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT sin(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT cos(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT tan(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT tan(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT asin(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT acos(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT atan(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT atan2(id, 1) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT degrees(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT radians(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT cot(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT cot(ts) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT typeof(id) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT typeof(note) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT typeof(location) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT not(null) FROM days ORDER BY ts"),
    (os.environ["DIFF_H2"], "SELECT stddev(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT stddev(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT variance(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT variance(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT var_pop(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT var_pop(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT stddev_pop(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT stddev_pop(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT ksum(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT ksum(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT nsum(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT nsum(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT approx_count_distinct(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT approx_count_distinct(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT approx_count_distinct(location) FROM days"),
    (os.environ["DIFF_H2"], "SELECT approx_count_distinct(ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT string_agg(note, ',') FROM days"),
    (os.environ["DIFF_H2"], "SELECT string_agg(note, ',') FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT corr(id, ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT corr(id, ts) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT regr_intercept(id, ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT regr_intercept(id, ts) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT regr_r2(id, ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT regr_r2(id, ts) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT stddev_samp(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT var_samp(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT first_not_null(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT first_not_null(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT first_not_null(note) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT last_not_null(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT last_not_null(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT last_not_null(note) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT bit_and(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT bit_and(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT bit_or(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT bit_or(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT bit_xor(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT bit_xor(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT geomean(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT geomean(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT skewness(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT skewness(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT mode(location) FROM days"),
    (os.environ["DIFF_H2"], "SELECT mode(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT mode(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT mode(location) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT approx_median(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT approx_median(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT approx_percentile(id, 0.5) FROM days"),
    (os.environ["DIFF_H2"], "SELECT approx_percentile(id, 0) FROM days"),
    (os.environ["DIFF_H2"], "SELECT approx_percentile(id, 1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT approx_percentile(id, 0.5) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT arg_max(note, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT arg_max(location, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT arg_max(note, id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT arg_max(ts, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT arg_min(id, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT arg_min(location, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT arg_min(id, id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT arg_min(ts, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT string_distinct_agg(note, ',') FROM days"),
    (os.environ["DIFF_H2"], "SELECT string_distinct_agg(location, ',') FROM days"),
    (os.environ["DIFF_H2"], "SELECT string_distinct_agg(note, ',') FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT string_distinct_agg(location, ',') FROM days GROUP BY id ORDER BY id"),
    (os.environ["DIFF_H2"], "SELECT kurtosis_pop(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT kurtosis_pop(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT skewness_pop(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT skewness_pop(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT vwap(id, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT vwap(id, id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT twap(id, ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT twap(id, ts) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT sparkline(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT sparkline(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT weighted_avg(id, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT weighted_avg(id, id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT weighted_stddev(id, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT weighted_stddev(id, id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT weighted_stddev_freq(id, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT weighted_stddev_freq(id, id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT weighted_stddev_rel(id, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT weighted_stddev_rel(id, id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT isOrdered(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT isOrdered(ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT isOrdered(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT percentile_disc(id, 0.5) FROM days"),
    (os.environ["DIFF_H2"], "SELECT percentile_disc(id, 0.5) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT percentile_cont(id, 0.5) FROM days"),
    (os.environ["DIFF_H2"], "SELECT percentile_cont(id, 0.5) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT skewness_samp(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT skewness_samp(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT quantile_cont(id, 0.5) FROM days"),
    (os.environ["DIFF_H2"], "SELECT quantile_cont(id, 0.5) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT quantile_disc(id, 0.5) FROM days"),
    (os.environ["DIFF_H2"], "SELECT quantile_disc(id, 0.5) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT glob(note, 'a*') FROM days"),
    (os.environ["DIFF_H2"], "SELECT glob(note, 'a*') FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT ilike(note, 'A%') FROM days"),
    (os.environ["DIFF_H2"], "SELECT ilike(note, 'A%') FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT like(note, 'a%') FROM days"),
    (os.environ["DIFF_H2"], "SELECT like(note, 'a%') FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT switch(id, 1, 'one', 'other') FROM days"),
    (os.environ["DIFF_H2"], "SELECT switch(id, 1, 'one', 'other') FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT bar(id, 0, 3, 3) FROM days"),
    (os.environ["DIFF_H2"], "SELECT bar(id, 0, 3, 3) FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT haversine_dist_deg(id, id, ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT haversine_dist_deg(id, id, ts) FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT timestamp_sequence(0, 1000000) FROM days"),
    (os.environ["DIFF_H2"], "SELECT timestamp_sequence(0, 1000000) FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT mid(id, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT mid(id, id) FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT spread(id, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT spread(id, id) FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT spread_bps(id, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT spread_bps(id, id) FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT wmid(id, id, id, id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT wmid(id, id, id, id) FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT between(id, 1, 2) FROM days"),
    (os.environ["DIFF_H2"], "SELECT between(id, 1, 2) FROM days WHERE id = 1"),
    (os.environ["DIFF_H2"], "SELECT id in (1, -1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT note in ('alpha', '') FROM days"),
    (os.environ["DIFF_H2"], "SELECT id = 1 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id <> 1 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id < 1 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id > 1 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id >= 1 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id <= 1 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id + 1 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id + null FROM days"),
    (os.environ["DIFF_H2"], "SELECT id - 1 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id - null FROM days"),
    (os.environ["DIFF_H2"], "SELECT id * 2 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id * null FROM days"),
    (os.environ["DIFF_H2"], "SELECT id / 2 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id / null FROM days"),
    (os.environ["DIFF_H2"], "SELECT id % 2 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id % null FROM days"),
    (os.environ["DIFF_H2"], "SELECT -id FROM days"),
    (os.environ["DIFF_H2"], "SELECT ~id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id + id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id - id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id * id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id / id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id % id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id || note FROM days"),
    (os.environ["DIFF_H2"], "SELECT id IS NULL FROM days"),
    (os.environ["DIFF_H2"], "SELECT id IS NOT NULL FROM days"),
    (os.environ["DIFF_H2"], "SELECT id BETWEEN 1 AND 2 FROM days"),
    (os.environ["DIFF_H2"], "SELECT id NOT BETWEEN 1 AND 2 FROM days"),
    (os.environ["DIFF_H2"], "SELECT note LIKE 'a%' FROM days"),
    (os.environ["DIFF_H2"], "SELECT note NOT LIKE 'a%' FROM days"),
    (os.environ["DIFF_H2"], "SELECT note ILIKE 'A%' FROM days"),
    (os.environ["DIFF_H2"], "SELECT note NOT ILIKE 'A%' FROM days"),
    (os.environ["DIFF_H2"], "SELECT note ~ 'a.*' FROM days"),
    (os.environ["DIFF_H2"], "SELECT note !~ 'a.*' FROM days"),
    (os.environ["DIFF_H2"], "SELECT id & id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id | id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id ^ id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id = id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id <> id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id < id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id > id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id >= id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id <= id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id != id FROM days"),
    (os.environ["DIFF_H2"], "SELECT id::string FROM days"),
    (os.environ["DIFF_H2"], "SELECT id::long FROM days"),
    (os.environ["DIFF_H2"], "SELECT id::int FROM days"),
    (os.environ["DIFF_H2"], "SELECT id::double FROM days"),
    (os.environ["DIFF_H2"], "SELECT id::float FROM days"),
    (os.environ["DIFF_H2"], "SELECT id::boolean FROM days"),
    (os.environ["DIFF_H2"], "SELECT id::byte FROM days"),
    (os.environ["DIFF_H2"], "SELECT id::short FROM days"),
    (os.environ["DIFF_H2"], "SELECT id::char FROM days"),
    (os.environ["DIFF_H2"], "SELECT location::symbol FROM days"),
    (os.environ["DIFF_H2"], "SELECT note::varchar FROM days"),
    (os.environ["DIFF_H2"], "SELECT id::date FROM days"),
    (os.environ["DIFF_H2"], "SELECT id::timestamp FROM days"),
    (os.environ["DIFF_H2"], "SELECT kurtosis_samp(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT kurtosis_samp(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT kurtosis(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT kurtosis(id) FROM days GROUP BY location ORDER BY location"),
    (os.environ["DIFF_H2"], "SELECT nanos(ts) FROM days"),
    (os.environ["DIFF_H2"], "SELECT nanos(id) FROM days"),
    (os.environ["DIFF_H2"], "SELECT to_utc(ts, 'UTC') FROM days"),
    (os.environ["DIFF_H2"], "SELECT to_timezone(ts, 'UTC') FROM days"),
    (os.environ["DIFF_H2"], "SELECT to_pg_date(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT current_schema() FROM days"),
    (os.environ["DIFF_H2"], "SELECT current_database() FROM days"),
    (os.environ["DIFF_H2"], "SELECT current_user() FROM days"),
    (os.environ["DIFF_H2"], "SELECT session_user() FROM days"),
    (os.environ["DIFF_H2"], "SELECT current_catalog() FROM days"),
    (os.environ["DIFF_H2"], "SELECT version() FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_is_in_recovery() FROM days"),
    (os.environ["DIFF_H2"], "SELECT format_type(1, 1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT regexp_replace(note, 'a', 'b') FROM days"),
    (os.environ["DIFF_H2"], "SELECT current_setting('server_version') FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_get_partkeydef(1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_get_expr(note, 1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT netmask('192.168.1.1/24') FROM days"),
    (os.environ["DIFF_H2"], "SELECT netmask(note) FROM days"),
    (os.environ["DIFF_H2"], "SELECT geo_distance_meters(0, 0, 0, 1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT geo_within_radius_latlon(0, 0, 0, 1, 200000) FROM days"),
    (os.environ["DIFF_H2"], "SELECT within_radius(0, 0, 3, 4, 5) FROM days"),
    (os.environ["DIFF_H2"], "SELECT within_box(0, 0, -1, -1, 1, 1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT make_geohash(2.0, 41.0, 20) FROM days"),
    (os.environ["DIFF_H2"], "SELECT to_uuid(1, 2) FROM days"),
    (os.environ["DIFF_H2"], "SELECT json_extract('{\"a\":1}', '$.a') FROM days"),
    (os.environ["DIFF_H2"], "SELECT to_char(from_base64('YWI=')) FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_catalog.version() FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_catalog.pg_get_userbyid(1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_catalog.pg_table_is_visible(1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_catalog.age(1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_catalog.current_schema() FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_catalog.current_database() FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_catalog.pg_is_in_recovery() FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_catalog.pg_get_partkeydef(1) FROM days"),
    (os.environ["DIFF_H2"], "SELECT pg_catalog.pg_get_expr(note, 1) FROM days"),
]
with open(os.path.join(os.environ["DIFF_H1"], "select_expr_arithmetic_queries.tsv"), encoding="utf-8") as manifest:
    queries.extend(
        (os.environ["DIFF_H1"], line.rstrip("\n").split("\t", 1)[1])
        for line in manifest
    )
with open(os.path.join(os.environ["DIFF_H1"], "select_expr_arithmetic_matrix_queries.tsv"), encoding="utf-8") as manifest:
    queries.extend(
        (os.environ["DIFF_H1"], line.rstrip("\n").split("\t", 1)[1])
        for line in manifest
    )
with open(os.path.join(os.environ["DIFF_H1"], "select_expr_arithmetic_edge_queries.tsv"), encoding="utf-8") as manifest:
    queries.extend(
        (os.environ["DIFF_H1"], line.rstrip("\n").split("\t", 1)[1])
        for line in manifest
    )
with open(os.path.join(os.environ["DIFF_H1"], "select_expr_arithmetic_temporal_matrix_queries.tsv"), encoding="utf-8") as manifest:
    queries.extend(
        (os.environ["DIFF_H1"], line.rstrip("\n").split("\t", 1)[1])
        for line in manifest
    )
with open(os.path.join(os.environ["DIFF_H1"], "group_by_arithmetic_queries.tsv"), encoding="utf-8") as manifest:
    queries.extend(
        (os.environ["DIFF_H1"], line.rstrip("\n").split("\t", 1)[1])
        for line in manifest
    )
with open(os.path.join(os.environ["DIFF_H1"], "group_by_multi_queries.tsv"), encoding="utf-8") as manifest:
    queries.extend(
        (os.environ["DIFF_H1"], line.rstrip("\n").split("\t", 1)[1])
        for line in manifest
    )
bin_path = os.environ["DIFF_BIN"]
for root, sql in queries:
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    rust = subprocess.check_output([bin_path, "query", "--data-dir", root, "--sql", sql], text=True)
    data_rows = rust.splitlines()[1:]
    if payload["count"] != len(data_rows):
        raise SystemExit(f"live count mismatch for {sql}: reference {payload['count']} rust {len(data_rows)}")
print(f"live-reference: {len(queries)} queries matched row counts against {http}")
group_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_arithmetic_queries.tsv")
group_captures = os.path.join(os.environ["DIFF_H1"], "group_by_arithmetic_oracle.jsonl")
with open(group_manifest, encoding="utf-8") as manifest:
    group_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(group_captures, encoding="utf-8") as captures:
    expected_groups = [json.loads(line) for line in captures]
if len(group_cases) != len(expected_groups):
    raise SystemExit("GROUP BY manifest and oracle captures differ in length")
for (name, sql), expected in zip(group_cases, expected_groups):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live GROUP BY mismatch for {name} field {field}")
print(f"live-reference-full: {len(group_cases)} GROUP BY queries match columns, dataset, and count")
error_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_arithmetic_errors_queries.tsv")
error_captures = os.path.join(os.environ["DIFF_H1"], "group_by_arithmetic_errors_oracle.jsonl")
with open(error_manifest, encoding="utf-8") as manifest:
    error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(error_captures, encoding="utf-8") as captures:
    expected_errors = [json.loads(line) for line in captures]
if len(error_cases) != len(expected_errors):
    raise SystemExit("GROUP BY error manifest and oracle captures differ in length")
for (name, sql, _, _), expected in zip(error_cases, expected_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live error mismatch for {name} field {field}: {payload.get(field)!r} != {expected.get(field)!r}")
print(f"live-reference-errors: {len(error_cases)} GROUP BY errors match message and position")
multi_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_multi_queries.tsv")
multi_captures = os.path.join(os.environ["DIFF_H1"], "group_by_multi_oracle.jsonl")
with open(multi_manifest, encoding="utf-8") as manifest:
    multi_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(multi_captures, encoding="utf-8") as captures:
    expected_multi = [json.loads(line) for line in captures]
if len(multi_cases) != len(expected_multi):
    raise SystemExit("multi-key GROUP BY manifest and oracle captures differ in length")
for (name, sql), expected in zip(multi_cases, expected_multi):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live multi-key GROUP BY mismatch for {name} field {field}")
print(f"live-reference-full: {len(multi_cases)} multi-key GROUP BY queries match columns, dataset, and count")
multi_error_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_multi_errors_queries.tsv")
multi_error_captures = os.path.join(os.environ["DIFF_H1"], "group_by_multi_errors_oracle.jsonl")
with open(multi_error_manifest, encoding="utf-8") as manifest:
    multi_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(multi_error_captures, encoding="utf-8") as captures:
    expected_multi_errors = [json.loads(line) for line in captures]
if len(multi_error_cases) != len(expected_multi_errors):
    raise SystemExit("multi-key GROUP BY error manifest and oracle captures differ in length")
for (name, sql, _, _), expected in zip(multi_error_cases, expected_multi_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live multi-key GROUP BY error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(multi_error_cases)} multi-key GROUP BY errors match message and position")
multi_aggregate_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_multi_aggregate_queries.tsv")
multi_aggregate_captures = os.path.join(os.environ["DIFF_H1"], "group_by_multi_aggregate_oracle.jsonl")
with open(multi_aggregate_manifest, encoding="utf-8") as manifest:
    multi_aggregate_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(multi_aggregate_captures, encoding="utf-8") as captures:
    expected_multi_aggregates = [json.loads(line) for line in captures]
if len(multi_aggregate_cases) != len(expected_multi_aggregates):
    raise SystemExit("multi-aggregate GROUP BY manifest and oracle captures differ in length")
for (name, sql), expected in zip(multi_aggregate_cases, expected_multi_aggregates):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live multi-aggregate GROUP BY mismatch for {name} field {field}")
print(f"live-reference-full: {len(multi_aggregate_cases)} multi-aggregate GROUP BY queries match columns, dataset, and count")
multi_aggregate_error_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_multi_aggregate_errors_queries.tsv")
multi_aggregate_error_captures = os.path.join(os.environ["DIFF_H1"], "group_by_multi_aggregate_errors_oracle.jsonl")
with open(multi_aggregate_error_manifest, encoding="utf-8") as manifest:
    multi_aggregate_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(multi_aggregate_error_captures, encoding="utf-8") as captures:
    expected_multi_aggregate_errors = [json.loads(line) for line in captures]
if len(multi_aggregate_error_cases) != len(expected_multi_aggregate_errors):
    raise SystemExit("multi-aggregate GROUP BY error manifest and oracle captures differ in length")
for (name, sql, _, _), expected in zip(multi_aggregate_error_cases, expected_multi_aggregate_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live multi-aggregate GROUP BY error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(multi_aggregate_error_cases)} multi-aggregate GROUP BY errors match message and position")
special_aggregate_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_multi_special_aggregates_queries.tsv")
special_aggregate_captures = os.path.join(os.environ["DIFF_H1"], "group_by_multi_special_aggregates_oracle.jsonl")
with open(special_aggregate_manifest, encoding="utf-8") as manifest:
    special_aggregate_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(special_aggregate_captures, encoding="utf-8") as captures:
    expected_special_aggregates = [json.loads(line) for line in captures]
if len(special_aggregate_cases) != len(expected_special_aggregates):
    raise SystemExit("special aggregate GROUP BY manifest and captures differ in length")
for (name, sql), expected in zip(special_aggregate_cases, expected_special_aggregates):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live special aggregate GROUP BY mismatch for {name} field {field}")
print(f"live-reference-full: {len(special_aggregate_cases)} special aggregate GROUP BY queries match columns, dataset, and count")
special_error_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_multi_special_aggregate_errors_queries.tsv")
special_error_captures = os.path.join(os.environ["DIFF_H1"], "group_by_multi_special_aggregate_errors_oracle.jsonl")
with open(special_error_manifest, encoding="utf-8") as manifest:
    special_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(special_error_captures, encoding="utf-8") as captures:
    expected_special_errors = [json.loads(line) for line in captures]
if len(special_error_cases) != len(expected_special_errors):
    raise SystemExit("special aggregate GROUP BY error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(special_error_cases, expected_special_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live special aggregate GROUP BY error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(special_error_cases)} special aggregate GROUP BY errors match message and position")
weighted_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_multi_weighted_aggregates_queries.tsv")
weighted_captures = os.path.join(os.environ["DIFF_H1"], "group_by_multi_weighted_aggregates_oracle.jsonl")
with open(weighted_manifest, encoding="utf-8") as manifest:
    weighted_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(weighted_captures, encoding="utf-8") as captures:
    expected_weighted = [json.loads(line) for line in captures]
if len(weighted_cases) != len(expected_weighted):
    raise SystemExit("weighted aggregate GROUP BY manifest and captures differ in length")
for (name, sql), expected in zip(weighted_cases, expected_weighted):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live weighted aggregate GROUP BY mismatch for {name} field {field}")
print(f"live-reference-full: {len(weighted_cases)} weighted/pair aggregate GROUP BY queries match columns, dataset, and count")
weighted_error_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_multi_weighted_aggregate_errors_queries.tsv")
weighted_error_captures = os.path.join(os.environ["DIFF_H1"], "group_by_multi_weighted_aggregate_errors_oracle.jsonl")
with open(weighted_error_manifest, encoding="utf-8") as manifest:
    weighted_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(weighted_error_captures, encoding="utf-8") as captures:
    expected_weighted_errors = [json.loads(line) for line in captures]
if len(weighted_error_cases) != len(expected_weighted_errors):
    raise SystemExit("weighted aggregate GROUP BY error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(weighted_error_cases, expected_weighted_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live weighted aggregate GROUP BY error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(weighted_error_cases)} weighted aggregate GROUP BY errors match message and position")
keys_only_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_keys_only_queries.tsv")
keys_only_captures = os.path.join(os.environ["DIFF_H1"], "group_by_keys_only_oracle.jsonl")
with open(keys_only_manifest, encoding="utf-8") as manifest:
    keys_only_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(keys_only_captures, encoding="utf-8") as captures:
    expected_keys_only = [json.loads(line) for line in captures]
if len(keys_only_cases) != len(expected_keys_only):
    raise SystemExit("key-only GROUP BY manifest and captures differ in length")
for (name, sql), expected in zip(keys_only_cases, expected_keys_only):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live key-only GROUP BY mismatch for {name} field {field}")
print(f"live-reference-full: {len(keys_only_cases)} key-only GROUP BY queries match columns, dataset, and count")
keys_only_error_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_keys_only_errors_queries.tsv")
keys_only_error_captures = os.path.join(os.environ["DIFF_H1"], "group_by_keys_only_errors_oracle.jsonl")
with open(keys_only_error_manifest, encoding="utf-8") as manifest:
    keys_only_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(keys_only_error_captures, encoding="utf-8") as captures:
    expected_keys_only_errors = [json.loads(line) for line in captures]
if len(keys_only_error_cases) != len(expected_keys_only_errors):
    raise SystemExit("key-only GROUP BY error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(keys_only_error_cases, expected_keys_only_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live key-only GROUP BY error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(keys_only_error_cases)} key-only GROUP BY errors match message and position")
scalar_keys_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_keys_scalar_queries.tsv")
scalar_keys_captures = os.path.join(os.environ["DIFF_H1"], "group_by_keys_scalar_oracle.jsonl")
with open(scalar_keys_manifest, encoding="utf-8") as manifest:
    scalar_key_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(scalar_keys_captures, encoding="utf-8") as captures:
    expected_scalar_keys = [json.loads(line) for line in captures]
if len(scalar_key_cases) != len(expected_scalar_keys):
    raise SystemExit("scalar key GROUP BY manifest and captures differ in length")
for (name, sql), expected in zip(scalar_key_cases, expected_scalar_keys):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live scalar key GROUP BY mismatch for {name} field {field}")
print(f"live-reference-full: {len(scalar_key_cases)} scalar key GROUP BY queries match columns, dataset, and count")
function_keys_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_keys_function_queries.tsv")
function_keys_captures = os.path.join(os.environ["DIFF_H1"], "group_by_keys_function_oracle.jsonl")
with open(function_keys_manifest, encoding="utf-8") as manifest:
    function_key_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(function_keys_captures, encoding="utf-8") as captures:
    expected_function_keys = [json.loads(line) for line in captures]
if len(function_key_cases) != len(expected_function_keys):
    raise SystemExit("function key GROUP BY manifest and captures differ in length")
for (name, sql), expected in zip(function_key_cases, expected_function_keys):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live function key GROUP BY mismatch for {name} field {field}")
print(f"live-reference-full: {len(function_key_cases)} function key GROUP BY queries match columns, dataset, and count")
function_key_error_manifest = os.path.join(os.environ["DIFF_H1"], "group_by_keys_function_errors_queries.tsv")
function_key_error_captures = os.path.join(os.environ["DIFF_H1"], "group_by_keys_function_errors_oracle.jsonl")
with open(function_key_error_manifest, encoding="utf-8") as manifest:
    function_key_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(function_key_error_captures, encoding="utf-8") as captures:
    expected_function_key_errors = [json.loads(line) for line in captures]
if len(function_key_error_cases) != len(expected_function_key_errors):
    raise SystemExit("function key GROUP BY error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(function_key_error_cases, expected_function_key_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live function key GROUP BY error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(function_key_error_cases)} function key GROUP BY errors match message and position")
trim_control_captures = os.path.join(os.environ["DIFF_H1"], "trim_control_characters_oracle.jsonl")
with open(trim_control_captures, encoding="utf-8") as captures:
    expected_trim_controls = [json.loads(line) for line in captures]
for expected in expected_trim_controls:
    name = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": name})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live trim control character mismatch for SQL {name!r} field {field}")
print(f"live-reference-full: {len(expected_trim_controls)} trim control character queries match columns, dataset, and count")
trim_boundary_captures = os.path.join(os.environ["DIFF_H1"], "trim_character_boundaries_oracle.jsonl")
with open(trim_boundary_captures, encoding="utf-8") as captures:
    expected_trim_boundaries = [json.loads(line) for line in captures]
for expected in expected_trim_boundaries:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live trim character boundary mismatch for U+ control case SQL {sql!r} field {field}")
print(f"live-reference-full: {len(expected_trim_boundaries)} trim character boundary queries match columns, dataset, and count")
for trim_function in ("ltrim", "rtrim"):
    boundary_captures = os.path.join(
        os.environ["DIFF_H1"], f"{trim_function}_character_boundaries_oracle.jsonl"
    )
    with open(boundary_captures, encoding="utf-8") as captures:
        expected_boundaries = [json.loads(line) for line in captures]
    for expected in expected_boundaries:
        sql = expected["query"]
        url = http + "?" + urllib.parse.urlencode({"query": sql})
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
        for field in ("columns", "dataset", "count"):
            if payload.get(field) != expected.get(field):
                raise SystemExit(
                    f"live {trim_function} character boundary mismatch for SQL {sql!r} field {field}"
                )
    print(
        f"live-reference-full: {len(expected_boundaries)} {trim_function} character boundary queries match columns, dataset, and count"
    )
trim_unicode_captures = os.path.join(os.environ["DIFF_H1"], "trim_unicode_edge_oracle.jsonl")
with open(trim_unicode_captures, encoding="utf-8") as captures:
    expected_trim_unicode = [json.loads(line) for line in captures]
for expected in expected_trim_unicode:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Unicode trim edge mismatch for SQL {sql!r} field {field}")
print(f"live-reference-full: {len(expected_trim_unicode)} Unicode trim edge queries match columns, dataset, and count")
trim_emoji_captures = os.path.join(os.environ["DIFF_H1"], "trim_emoji_oracle.jsonl")
with open(trim_emoji_captures, encoding="utf-8") as captures:
    expected_trim_emoji = [json.loads(line) for line in captures]
for expected in expected_trim_emoji:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live emoji trim edge mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_trim_emoji)} emoji trim edge queries match columns, dataset, and count")
trim_keycap_captures = os.path.join(os.environ["DIFF_H1"], "trim_keycap_skin_oracle.jsonl")
with open(trim_keycap_captures, encoding="utf-8") as captures:
    expected_trim_keycaps = [json.loads(line) for line in captures]
for expected in expected_trim_keycaps:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live keycap/skin-tone trim mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_trim_keycaps)} keycap/skin-tone trim queries match columns, dataset, and count")
trim_flag_captures = os.path.join(os.environ["DIFF_H1"], "trim_flag_oracle.jsonl")
with open(trim_flag_captures, encoding="utf-8") as captures:
    expected_trim_flags = [json.loads(line) for line in captures]
for expected in expected_trim_flags:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live regional/tag flag trim mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_trim_flags)} regional/tag flag trim queries match columns, dataset, and count")
trim_emoji_variant_captures = os.path.join(os.environ["DIFF_H1"], "trim_emoji_variants_oracle.jsonl")
with open(trim_emoji_variant_captures, encoding="utf-8") as captures:
    expected_trim_emoji_variants = [json.loads(line) for line in captures]
for expected in expected_trim_emoji_variants:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live varied emoji/flag trim mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_trim_emoji_variants)} varied emoji/flag trim queries match columns, dataset, and count")
trim_column_captures = os.path.join(os.environ["DIFF_H1"], "../trim-cases/trim_column_oracle.jsonl")
with open(trim_column_captures, encoding="utf-8") as captures:
    expected_trim_columns = [json.loads(line) for line in captures]
for expected in expected_trim_columns:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live trim column mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_trim_columns)} trim column queries match columns, dataset, and count")
trim_where_captures = os.path.join(os.environ["DIFF_H1"], "../trim-cases/where_trim_oracle.jsonl")
with open(trim_where_captures, encoding="utf-8") as captures:
    expected_trim_where = [json.loads(line) for line in captures]
for expected in expected_trim_where:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live trim WHERE mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_trim_where)} trim WHERE queries match columns, dataset, and count")
trim_where_error_captures = os.path.join(
    os.environ["DIFF_H1"], "../trim-cases/where_trim_errors_oracle.jsonl"
)
with open(trim_where_error_captures, encoding="utf-8") as captures:
    expected_trim_where_errors = [json.loads(line) for line in captures]
for expected in expected_trim_where_errors:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live trim WHERE error mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-errors: {len(expected_trim_where_errors)} trim WHERE errors match message and position")
text_scalar_where_captures = os.path.join(
    os.environ["DIFF_H1"], "../trim-cases/where_text_scalar_oracle.jsonl"
)
with open(text_scalar_where_captures, encoding="utf-8") as captures:
    expected_text_scalar_where = [json.loads(line) for line in captures]
for expected in expected_text_scalar_where:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live text scalar WHERE mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_text_scalar_where)} text scalar WHERE queries match columns, dataset, and count")
text_scalar_in_captures = os.path.join(
    os.environ["DIFF_H1"], "../trim-cases/where_text_in_oracle.jsonl"
)
with open(text_scalar_in_captures, encoding="utf-8") as captures:
    expected_text_scalar_in = [json.loads(line) for line in captures]
for expected in expected_text_scalar_in:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live text scalar IN mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_text_scalar_in)} text scalar IN queries match columns, dataset, and count")
text_scalar_in_error_captures = os.path.join(
    os.environ["DIFF_H1"], "../trim-cases/where_text_in_errors_oracle.jsonl"
)
with open(text_scalar_in_error_captures, encoding="utf-8") as captures:
    expected_text_scalar_in_errors = [json.loads(line) for line in captures]
for expected in expected_text_scalar_in_errors:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live text scalar IN error mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-errors: {len(expected_text_scalar_in_errors)} text scalar IN errors match message and position")
numeric_in_captures = os.path.join(
    os.environ["DIFF_H1"], "where_numeric_in_expr_oracle.jsonl"
)
with open(numeric_in_captures, encoding="utf-8") as captures:
    expected_numeric_in = [json.loads(line) for line in captures]
for expected in expected_numeric_in:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live numeric scalar IN mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_numeric_in)} numeric scalar IN queries match columns, dataset, and count")
numeric_in_error_captures = os.path.join(
    os.environ["DIFF_H1"], "where_numeric_in_expr_errors_oracle.jsonl"
)
with open(numeric_in_error_captures, encoding="utf-8") as captures:
    expected_numeric_in_errors = [json.loads(line) for line in captures]
for expected in expected_numeric_in_errors:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live numeric scalar IN error mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-errors: {len(expected_numeric_in_errors)} numeric scalar IN errors match message and position")
float_in_captures = os.path.join(os.environ["DIFF_H1"], "where_float_in_expr_oracle.jsonl")
with open(float_in_captures, encoding="utf-8") as captures:
    expected_float_in = [json.loads(line) for line in captures]
for expected in expected_float_in:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live FLOAT/DOUBLE IN mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_float_in)} FLOAT/DOUBLE IN queries match columns, dataset, and count")
float_in_error_captures = os.path.join(
    os.environ["DIFF_H1"], "where_float_in_expr_errors_oracle.jsonl"
)
with open(float_in_error_captures, encoding="utf-8") as captures:
    expected_float_in_errors = [json.loads(line) for line in captures]
for expected in expected_float_in_errors:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live FLOAT/DOUBLE IN error mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-errors: {len(expected_float_in_errors)} FLOAT/DOUBLE IN errors match message and position")
boolean_in_error_captures = os.path.join(
    os.environ["DIFF_H1"], "where_boolean_in_expr_errors_oracle.jsonl"
)
with open(boolean_in_error_captures, encoding="utf-8") as captures:
    expected_boolean_in_errors = [json.loads(line) for line in captures]
for expected in expected_boolean_in_errors:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live BOOLEAN IN error mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-errors: {len(expected_boolean_in_errors)} BOOLEAN IN errors match message and position")
temporal_in_captures = os.path.join(
    os.environ["DIFF_H1"], "where_temporal_in_expr_oracle.jsonl"
)
with open(temporal_in_captures, encoding="utf-8") as captures:
    expected_temporal_in = [json.loads(line) for line in captures]
for expected in expected_temporal_in:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live DATE/TIMESTAMP IN mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_temporal_in)} DATE/TIMESTAMP IN queries match columns, dataset, and count")
temporal_in_error_captures = os.path.join(
    os.environ["DIFF_H1"], "where_temporal_in_expr_errors_oracle.jsonl"
)
with open(temporal_in_error_captures, encoding="utf-8") as captures:
    expected_temporal_in_errors = [json.loads(line) for line in captures]
for expected in expected_temporal_in_errors:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live DATE/TIMESTAMP IN error mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-errors: {len(expected_temporal_in_errors)} DATE/TIMESTAMP IN errors match message and position")
geohash_in_error_captures = os.path.join(
    os.environ["DIFF_H1"], "where_geohash_in_expr_errors_oracle.jsonl"
)
with open(geohash_in_error_captures, encoding="utf-8") as captures:
    expected_geohash_in_errors = [json.loads(line) for line in captures]
for expected in expected_geohash_in_errors:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live GEOHASH IN error mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-errors: {len(expected_geohash_in_errors)} GEOHASH IN errors match message and position")
uuid_in_captures = os.path.join(os.environ["DIFF_H1"], "where_uuid_in_expr_oracle.jsonl")
with open(uuid_in_captures, encoding="utf-8") as captures:
    expected_uuid_in = [json.loads(line) for line in captures]
for expected in expected_uuid_in:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live UUID IN mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_uuid_in)} UUID IN queries match columns, dataset, and count")
uuid_in_error_captures = os.path.join(
    os.environ["DIFF_H1"], "where_uuid_in_expr_errors_oracle.jsonl"
)
with open(uuid_in_error_captures, encoding="utf-8") as captures:
    expected_uuid_in_errors = [json.loads(line) for line in captures]
for expected in expected_uuid_in_errors:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live UUID IN error mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-errors: {len(expected_uuid_in_errors)} UUID IN errors match message and position")
ipv4_in_captures = os.path.join(os.environ["DIFF_H1"], "where_ipv4_in_expr_oracle.jsonl")
with open(ipv4_in_captures, encoding="utf-8") as captures:
    expected_ipv4_in = [json.loads(line) for line in captures]
for expected in expected_ipv4_in:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live IPv4 IN mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_ipv4_in)} IPv4 IN queries match columns, dataset, and count")
ipv4_in_error_captures = os.path.join(
    os.environ["DIFF_H1"], "where_ipv4_in_expr_errors_oracle.jsonl"
)
with open(ipv4_in_error_captures, encoding="utf-8") as captures:
    expected_ipv4_in_errors = [json.loads(line) for line in captures]
for expected in expected_ipv4_in_errors:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live IPv4 IN error mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-errors: {len(expected_ipv4_in_errors)} IPv4 IN errors match message and position")
cast_in_captures = os.path.join(os.environ["DIFF_H1"], "where_cast_in_expr_oracle.jsonl")
with open(cast_in_captures, encoding="utf-8") as captures:
    expected_cast_in = [json.loads(line) for line in captures]
for expected in expected_cast_in:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live CAST IN mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_cast_in)} CAST IN queries match columns, dataset, and count")
cast_in_error_captures = os.path.join(
    os.environ["DIFF_H1"], "where_cast_in_expr_errors_oracle.jsonl"
)
with open(cast_in_error_captures, encoding="utf-8") as captures:
    expected_cast_in_errors = [json.loads(line) for line in captures]
for expected in expected_cast_in_errors:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live CAST IN error mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-errors: {len(expected_cast_in_errors)} CAST IN errors match message and position")
symbol_char_in_captures = os.path.join(os.environ["DIFF_H1"], "where_symbol_char_in_oracle.jsonl")
with open(symbol_char_in_captures, encoding="utf-8") as captures:
    expected_symbol_char_in = [json.loads(line) for line in captures]
for expected in expected_symbol_char_in:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live SYMBOL/CHAR IN mismatch for {expected['case']!r} field {field}")
print(f"live-reference-full: {len(expected_symbol_char_in)} SYMBOL/CHAR IN queries match columns, dataset, and count")
symbol_char_in_error_captures = os.path.join(os.environ["DIFF_H1"], "where_symbol_char_in_errors_oracle.jsonl")
with open(symbol_char_in_error_captures, encoding="utf-8") as captures:
    expected_symbol_char_in_errors = [json.loads(line) for line in captures if "error" in json.loads(line)]
for expected in expected_symbol_char_in_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live SYMBOL/CHAR IN error mismatch for {expected['case']!r} field {field}")
print(f"live-reference-errors: {len(expected_symbol_char_in_errors)} SYMBOL/CHAR IN errors match message and position")
string_varchar_in_captures = os.path.join(os.environ["DIFF_H1"], "where_string_varchar_in_oracle.jsonl")
with open(string_varchar_in_captures, encoding="utf-8") as captures:
    expected_string_varchar_in = [json.loads(line) for line in captures]
for expected in expected_string_varchar_in:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live STRING/VARCHAR IN mismatch for {expected['case']!r} field {field}")
print(f"live-reference-full: {len(expected_string_varchar_in)} STRING/VARCHAR IN queries match columns, dataset, and count")
string_varchar_in_error_captures = os.path.join(os.environ["DIFF_H1"], "where_string_varchar_in_errors_oracle.jsonl")
with open(string_varchar_in_error_captures, encoding="utf-8") as captures:
    expected_string_varchar_in_errors = [json.loads(line) for line in captures]
for expected in expected_string_varchar_in_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live STRING/VARCHAR IN error mismatch for {expected['case']!r} field {field}")
print(f"live-reference-errors: {len(expected_string_varchar_in_errors)} STRING/VARCHAR IN errors match message and position")
qualified_numeric_in_captures = os.path.join(os.environ["DIFF_H1"], "where_qualified_numeric_in_oracle.jsonl")
with open(qualified_numeric_in_captures, encoding="utf-8") as captures:
    expected_qualified_numeric_in = [json.loads(line) for line in captures]
for expected in expected_qualified_numeric_in:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live qualified numeric IN mismatch for {expected['case']!r} field {field}")
print(f"live-reference-full: {len(expected_qualified_numeric_in)} table-qualified numeric IN queries match columns, dataset, and count")
qualified_numeric_in_error_captures = os.path.join(os.environ["DIFF_H1"], "where_qualified_numeric_in_errors_oracle.jsonl")
with open(qualified_numeric_in_error_captures, encoding="utf-8") as captures:
    expected_qualified_numeric_in_errors = [json.loads(line) for line in captures]
for expected in expected_qualified_numeric_in_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live qualified numeric IN error mismatch for {expected['case']!r} field {field}")
print(f"live-reference-errors: {len(expected_qualified_numeric_in_errors)} table-qualified numeric IN errors match message and position")
qualified_temporal_in_captures = os.path.join(os.environ["DIFF_H1"], "where_qualified_temporal_in_oracle.jsonl")
with open(qualified_temporal_in_captures, encoding="utf-8") as captures:
    expected_qualified_temporal_in = [json.loads(line) for line in captures]
for expected in expected_qualified_temporal_in:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live qualified temporal IN mismatch for {expected['case']!r} field {field}")
print(f"live-reference-full: {len(expected_qualified_temporal_in)} table-qualified temporal IN queries match columns, dataset, and count")
qualified_temporal_in_error_captures = os.path.join(os.environ["DIFF_H1"], "where_qualified_temporal_in_errors_oracle.jsonl")
with open(qualified_temporal_in_error_captures, encoding="utf-8") as captures:
    expected_qualified_temporal_in_errors = [json.loads(line) for line in captures]
for expected in expected_qualified_temporal_in_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live qualified temporal IN error mismatch for {expected['case']!r} field {field}")
print(f"live-reference-errors: {len(expected_qualified_temporal_in_errors)} table-qualified temporal IN errors match message and position")
qualified_symbol_char_in_captures = os.path.join(os.environ["DIFF_H1"], "where_qualified_symbol_char_in_oracle.jsonl")
with open(qualified_symbol_char_in_captures, encoding="utf-8") as captures:
    expected_qualified_symbol_char_in = [json.loads(line) for line in captures]
for expected in expected_qualified_symbol_char_in:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live qualified SYMBOL/CHAR IN mismatch for {expected['case']!r} field {field}")
print(f"live-reference-full: {len(expected_qualified_symbol_char_in)} table-qualified SYMBOL/CHAR IN queries match columns, dataset, and count")
qualified_symbol_char_in_error_captures = os.path.join(os.environ["DIFF_H1"], "where_qualified_symbol_char_in_errors_oracle.jsonl")
with open(qualified_symbol_char_in_error_captures, encoding="utf-8") as captures:
    expected_qualified_symbol_char_in_errors = [json.loads(line) for line in captures]
for expected in expected_qualified_symbol_char_in_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live qualified SYMBOL/CHAR IN error mismatch for {expected['case']!r} field {field}")
print(f"live-reference-errors: {len(expected_qualified_symbol_char_in_errors)} table-qualified SYMBOL/CHAR IN errors match message and position")
qualified_boolean_in_error_captures = os.path.join(os.environ["DIFF_H1"], "where_qualified_boolean_in_errors_oracle.jsonl")
with open(qualified_boolean_in_error_captures, encoding="utf-8") as captures:
    expected_qualified_boolean_in_errors = [json.loads(line) for line in captures]
for expected in expected_qualified_boolean_in_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live qualified BOOLEAN IN error mismatch for {expected['case']!r} field {field}")
print(f"live-reference-errors: {len(expected_qualified_boolean_in_errors)} table-qualified BOOLEAN IN errors match message and position")
alias_numeric_in_captures = os.path.join(os.environ["DIFF_H1"], "where_alias_numeric_in_oracle.jsonl")
with open(alias_numeric_in_captures, encoding="utf-8") as captures:
    expected_alias_numeric_in = [json.loads(line) for line in captures]
for expected in expected_alias_numeric_in:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live alias numeric IN mismatch for {expected['case']!r} field {field}")
print(f"live-reference-full: {len(expected_alias_numeric_in)} alias-qualified numeric IN queries match columns, dataset, and count")
alias_numeric_boolean_in_error_captures = os.path.join(os.environ["DIFF_H1"], "where_alias_numeric_boolean_in_errors_oracle.jsonl")
with open(alias_numeric_boolean_in_error_captures, encoding="utf-8") as captures:
    expected_alias_numeric_boolean_in_errors = [json.loads(line) for line in captures]
for expected in expected_alias_numeric_boolean_in_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live alias numeric/BOOLEAN IN error mismatch for {expected['case']!r} field {field}")
print(f"live-reference-errors: {len(expected_alias_numeric_boolean_in_errors)} alias-qualified numeric/BOOLEAN IN errors match message and position")
alias_temporal_in_captures = os.path.join(os.environ["DIFF_H1"], "where_alias_temporal_in_oracle.jsonl")
with open(alias_temporal_in_captures, encoding="utf-8") as captures:
    expected_alias_temporal_in = [json.loads(line) for line in captures]
for expected in expected_alias_temporal_in:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live alias temporal IN mismatch for {expected['case']!r} field {field}")
print(f"live-reference-full: {len(expected_alias_temporal_in)} alias-qualified temporal IN queries match columns, dataset, and count")
alias_temporal_in_error_captures = os.path.join(os.environ["DIFF_H1"], "where_alias_temporal_in_errors_oracle.jsonl")
with open(alias_temporal_in_error_captures, encoding="utf-8") as captures:
    expected_alias_temporal_in_errors = [json.loads(line) for line in captures]
for expected in expected_alias_temporal_in_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live alias temporal IN error mismatch for {expected['case']!r} field {field}")
print(f"live-reference-errors: {len(expected_alias_temporal_in_errors)} alias-qualified temporal IN errors match message and position")
alias_text_in_captures = os.path.join(os.environ["DIFF_H1"], "where_alias_text_in_oracle.jsonl")
with open(alias_text_in_captures, encoding="utf-8") as captures:
    expected_alias_text_in = [json.loads(line) for line in captures]
for expected in expected_alias_text_in:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live alias text IN mismatch for {expected['case']!r} field {field}")
print(f"live-reference-full: {len(expected_alias_text_in)} alias-qualified STRING/VARCHAR/SYMBOL/CHAR IN queries match columns, dataset, and count")
alias_text_in_error_captures = os.path.join(os.environ["DIFF_H1"], "where_alias_text_in_errors_oracle.jsonl")
with open(alias_text_in_error_captures, encoding="utf-8") as captures:
    expected_alias_text_in_errors = [json.loads(line) for line in captures]
for expected in expected_alias_text_in_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live alias text IN error mismatch for {expected['case']!r} field {field}")
print(f"live-reference-errors: {len(expected_alias_text_in_errors)} alias-qualified STRING/VARCHAR/SYMBOL/CHAR IN errors match message and position")
alias_in_boolean_logic_captures = os.path.join(os.environ["DIFF_H1"], "where_alias_in_boolean_logic_oracle.jsonl")
with open(alias_in_boolean_logic_captures, encoding="utf-8") as captures:
    expected_alias_in_boolean_logic = [json.loads(line) for line in captures]
for expected in expected_alias_in_boolean_logic:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live alias IN boolean composition mismatch for {expected['case']!r} field {field}")
print(f"live-reference-full: {len(expected_alias_in_boolean_logic)} alias IN/NOT IN boolean-composition queries match columns, dataset, and count")
alias_in_boolean_logic_error_captures = os.path.join(os.environ["DIFF_H1"], "where_alias_in_boolean_logic_errors_oracle.jsonl")
with open(alias_in_boolean_logic_error_captures, encoding="utf-8") as captures:
    expected_alias_in_boolean_logic_errors = [json.loads(line) for line in captures]
for expected in expected_alias_in_boolean_logic_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live alias IN boolean-composition error mismatch for {expected['case']!r} field {field}")
print(f"live-reference-errors: {len(expected_alias_in_boolean_logic_errors)} alias IN/NOT IN boolean-composition errors match message and position")
text_scalar_where_error_captures = os.path.join(
    os.environ["DIFF_H1"], "../trim-cases/where_text_scalar_errors_oracle.jsonl"
)
with open(text_scalar_where_error_captures, encoding="utf-8") as captures:
    expected_text_scalar_where_errors = [json.loads(line) for line in captures]
for expected in expected_text_scalar_where_errors:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as response:
        payload = json.loads(response.read())
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live text scalar WHERE error mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-errors: {len(expected_text_scalar_where_errors)} text scalar WHERE errors match message and position")
text_is_null_captures = os.path.join(
    os.environ["DIFF_H1"], "../trim-cases/where_text_is_null_oracle.jsonl"
)
with open(text_is_null_captures, encoding="utf-8") as captures:
    expected_text_is_null = [json.loads(line) for line in captures]
for expected in expected_text_is_null:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live scalar IS NULL WHERE mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_text_is_null)} scalar IS NULL WHERE queries match columns, dataset, and count")
is_null_expression_captures = os.path.join(
    os.environ["DIFF_H1"], "where_is_null_expr_oracle.jsonl"
)
with open(is_null_expression_captures, encoding="utf-8") as captures:
    expected_is_null_expressions = [json.loads(line) for line in captures]
for expected in expected_is_null_expressions:
    sql = expected["query"]
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(
                f"live arithmetic/parenthesized IS NULL mismatch for {expected.get('case', sql)!r} field {field}"
            )
print(f"live-reference-full: {len(expected_is_null_expressions)} arithmetic/parenthesized IS NULL queries match columns, dataset, and count")
not_projection_manifest = os.path.join(os.environ["DIFF_H1"], "not_projection_queries.tsv")
not_projection_captures = os.path.join(os.environ["DIFF_H1"], "not_projection_oracle.jsonl")
with open(not_projection_manifest, encoding="utf-8") as manifest:
    not_projection_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(not_projection_captures, encoding="utf-8") as captures:
    expected_not_projections = [json.loads(line) for line in captures]
if len(not_projection_cases) != len(expected_not_projections):
    raise SystemExit("NOT projection manifest and captures differ in length")
for (name, sql), expected in zip(not_projection_cases, expected_not_projections):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live NOT projection mismatch for {name} field {field}")
print(f"live-reference-full: {len(not_projection_cases)} NOT projection queries match columns, dataset, and count")
not_projection_error_manifest = os.path.join(os.environ["DIFF_H1"], "not_projection_errors_queries.tsv")
not_projection_error_captures = os.path.join(os.environ["DIFF_H1"], "not_projection_errors_oracle.jsonl")
with open(not_projection_error_manifest, encoding="utf-8") as manifest:
    not_projection_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(not_projection_error_captures, encoding="utf-8") as captures:
    expected_not_projection_errors = [json.loads(line) for line in captures]
if len(not_projection_error_cases) != len(expected_not_projection_errors):
    raise SystemExit("NOT projection error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(not_projection_error_cases, expected_not_projection_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live NOT projection error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(not_projection_error_cases)} NOT projection errors match message and position")
not_projection_nested_manifest = os.path.join(os.environ["DIFF_H1"], "not_projection_nested_queries.tsv")
not_projection_nested_captures = os.path.join(os.environ["DIFF_H1"], "not_projection_nested_oracle.jsonl")
with open(not_projection_nested_manifest, encoding="utf-8") as manifest:
    not_projection_nested_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(not_projection_nested_captures, encoding="utf-8") as captures:
    expected_not_projection_nested = [json.loads(line) for line in captures]
if len(not_projection_nested_cases) != len(expected_not_projection_nested):
    raise SystemExit("nested NOT projection manifest and captures differ in length")
for (name, sql), expected in zip(not_projection_nested_cases, expected_not_projection_nested):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live nested NOT projection mismatch for {name} field {field}")
print(f"live-reference-full: {len(not_projection_nested_cases)} nested NOT projection queries match columns, dataset, and count")
not_projection_nested_error_manifest = os.path.join(os.environ["DIFF_H1"], "not_projection_nested_errors_queries.tsv")
not_projection_nested_error_captures = os.path.join(os.environ["DIFF_H1"], "not_projection_nested_errors_oracle.jsonl")
with open(not_projection_nested_error_manifest, encoding="utf-8") as manifest:
    not_projection_nested_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(not_projection_nested_error_captures, encoding="utf-8") as captures:
    expected_not_projection_nested_errors = [json.loads(line) for line in captures]
if len(not_projection_nested_error_cases) != len(expected_not_projection_nested_errors):
    raise SystemExit("nested NOT projection error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(not_projection_nested_error_cases, expected_not_projection_nested_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live nested NOT projection error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(not_projection_nested_error_cases)} nested NOT projection errors match message and position")
not_projection_boolean_manifest = os.path.join(os.environ["DIFF_H1"], "not_projection_boolean_queries.tsv")
not_projection_boolean_captures = os.path.join(os.environ["DIFF_H1"], "not_projection_boolean_oracle.jsonl")
with open(not_projection_boolean_manifest, encoding="utf-8") as manifest:
    not_projection_boolean_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(not_projection_boolean_captures, encoding="utf-8") as captures:
    expected_not_projection_boolean = [json.loads(line) for line in captures]
if len(not_projection_boolean_cases) != len(expected_not_projection_boolean):
    raise SystemExit("boolean NOT projection manifest and captures differ in length")
for (name, sql), expected in zip(not_projection_boolean_cases, expected_not_projection_boolean):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live boolean NOT projection mismatch for {name} field {field}")
print(f"live-reference-full: {len(not_projection_boolean_cases)} boolean NOT projection queries match columns, dataset, and count")
not_projection_boolean_error_manifest = os.path.join(os.environ["DIFF_H1"], "not_projection_boolean_errors_queries.tsv")
not_projection_boolean_error_captures = os.path.join(os.environ["DIFF_H1"], "not_projection_boolean_errors_oracle.jsonl")
with open(not_projection_boolean_error_manifest, encoding="utf-8") as manifest:
    not_projection_boolean_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(not_projection_boolean_error_captures, encoding="utf-8") as captures:
    expected_not_projection_boolean_errors = [json.loads(line) for line in captures]
if len(not_projection_boolean_error_cases) != len(expected_not_projection_boolean_errors):
    raise SystemExit("boolean NOT projection error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(not_projection_boolean_error_cases, expected_not_projection_boolean_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live boolean NOT projection error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(not_projection_boolean_error_cases)} boolean NOT projection errors match message and position")
boolean_projection_manifest = os.path.join(os.environ["DIFF_H1"], "boolean_projection_queries.tsv")
boolean_projection_captures = os.path.join(os.environ["DIFF_H1"], "boolean_projection_oracle.jsonl")
with open(boolean_projection_manifest, encoding="utf-8") as manifest:
    boolean_projection_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(boolean_projection_captures, encoding="utf-8") as captures:
    expected_boolean_projections = [json.loads(line) for line in captures]
if len(boolean_projection_cases) != len(expected_boolean_projections):
    raise SystemExit("boolean projection manifest and captures differ in length")
for (name, sql), expected in zip(boolean_projection_cases, expected_boolean_projections):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live boolean projection mismatch for {name} field {field}")
print(f"live-reference-full: {len(boolean_projection_cases)} boolean projection queries match columns, dataset, and count")
boolean_projection_error_manifest = os.path.join(os.environ["DIFF_H1"], "boolean_projection_errors_queries.tsv")
boolean_projection_error_captures = os.path.join(os.environ["DIFF_H1"], "boolean_projection_errors_oracle.jsonl")
with open(boolean_projection_error_manifest, encoding="utf-8") as manifest:
    boolean_projection_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(boolean_projection_error_captures, encoding="utf-8") as captures:
    expected_boolean_projection_errors = [json.loads(line) for line in captures]
if len(boolean_projection_error_cases) != len(expected_boolean_projection_errors):
    raise SystemExit("boolean projection error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(boolean_projection_error_cases, expected_boolean_projection_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live boolean projection error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(boolean_projection_error_cases)} boolean projection errors match message and position")
boolean_predicate_manifest = os.path.join(os.environ["DIFF_H1"], "boolean_projection_predicates_queries.tsv")
boolean_predicate_captures = os.path.join(os.environ["DIFF_H1"], "boolean_projection_predicates_oracle.jsonl")
with open(boolean_predicate_manifest, encoding="utf-8") as manifest:
    boolean_predicate_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(boolean_predicate_captures, encoding="utf-8") as captures:
    expected_boolean_predicates = [json.loads(line) for line in captures]
if len(boolean_predicate_cases) != len(expected_boolean_predicates):
    raise SystemExit("boolean predicate manifest and captures differ in length")
for (name, sql), expected in zip(boolean_predicate_cases, expected_boolean_predicates):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live boolean predicate projection mismatch for {name} field {field}")
print(f"live-reference-full: {len(boolean_predicate_cases)} boolean predicate projections match columns, dataset, and count")
boolean_predicate_error_manifest = os.path.join(os.environ["DIFF_H1"], "boolean_projection_predicates_errors_queries.tsv")
boolean_predicate_error_captures = os.path.join(os.environ["DIFF_H1"], "boolean_projection_predicates_errors_oracle.jsonl")
with open(boolean_predicate_error_manifest, encoding="utf-8") as manifest:
    boolean_predicate_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(boolean_predicate_error_captures, encoding="utf-8") as captures:
    expected_boolean_predicate_errors = [json.loads(line) for line in captures]
if len(boolean_predicate_error_cases) != len(expected_boolean_predicate_errors):
    raise SystemExit("boolean predicate error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(boolean_predicate_error_cases, expected_boolean_predicate_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live QuestDB error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live boolean predicate error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(boolean_predicate_error_cases)} boolean predicate projection errors match message and position")
regex_java_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_extensions_queries.tsv")
regex_java_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_extensions_oracle.jsonl")
with open(regex_java_manifest, encoding="utf-8") as manifest:
    regex_java_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_captures, encoding="utf-8") as captures:
    expected_regex_java = [json.loads(line) for line in captures]
if len(regex_java_cases) != len(expected_regex_java):
    raise SystemExit("Java regex extension manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_cases, expected_regex_java):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java regex extension mismatch for {name} field {field}")
print(f"live-reference-full: {len(regex_java_cases)} Java regex extension queries match columns, dataset, and count")
regex_java_additional_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_additional_queries.tsv")
regex_java_additional_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_additional_oracle.jsonl")
with open(regex_java_additional_manifest, encoding="utf-8") as manifest:
    regex_java_additional_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_additional_captures, encoding="utf-8") as captures:
    expected_regex_java_additional = [json.loads(line) for line in captures]
if len(regex_java_additional_cases) != len(expected_regex_java_additional):
    raise SystemExit("additional Java regex manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_additional_cases, expected_regex_java_additional):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live additional Java regex mismatch for {name} field {field}")
print(f"live-reference-full: {len(regex_java_additional_cases)} additional Java regex queries match columns, dataset, and count")
regex_java_class_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_classes_queries.tsv")
regex_java_class_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_classes_oracle.jsonl")
with open(regex_java_class_manifest, encoding="utf-8") as manifest:
    regex_java_class_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_class_captures, encoding="utf-8") as captures:
    expected_regex_java_classes = [json.loads(line) for line in captures]
if len(regex_java_class_cases) != len(expected_regex_java_classes):
    raise SystemExit("Java regex class manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_class_cases, expected_regex_java_classes):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java regex class mismatch for {name} field {field}")
print(f"live-reference-full: {len(regex_java_class_cases)} Java regex class queries match columns, dataset, and count")
regex_java_block_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_blocks_queries.tsv")
regex_java_block_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_blocks_oracle.jsonl")
with open(regex_java_block_manifest, encoding="utf-8") as manifest:
    regex_java_block_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_block_captures, encoding="utf-8") as captures:
    expected_regex_java_blocks = [json.loads(line) for line in captures]
if len(regex_java_block_cases) != len(expected_regex_java_blocks):
    raise SystemExit("Java Unicode block manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_block_cases, expected_regex_java_blocks):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java Unicode block mismatch for {name} field {field}")
print(f"live-reference-full: {len(regex_java_block_cases)} Java Unicode block queries match columns, dataset, and count")
regex_java_block_error_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_block_errors_queries.tsv")
regex_java_block_error_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_block_errors_oracle.jsonl")
with open(regex_java_block_error_manifest, encoding="utf-8") as manifest:
    regex_java_block_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(regex_java_block_error_captures, encoding="utf-8") as captures:
    expected_regex_java_block_errors = [json.loads(line) for line in captures]
if len(regex_java_block_error_cases) != len(expected_regex_java_block_errors):
    raise SystemExit("Java Unicode block error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(regex_java_block_error_cases, expected_regex_java_block_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live Java Unicode block error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java Unicode block error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(regex_java_block_error_cases)} Java Unicode block errors match message and position")
regex_java_char_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_char_escapes_queries.tsv")
regex_java_char_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_char_escapes_oracle.jsonl")
with open(regex_java_char_manifest, encoding="utf-8") as manifest:
    regex_java_char_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_char_captures, encoding="utf-8") as captures:
    expected_regex_java_chars = [json.loads(line) for line in captures]
if len(regex_java_char_cases) != len(expected_regex_java_chars):
    raise SystemExit("Java character escape manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_char_cases, expected_regex_java_chars):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java character escape mismatch for {name} field {field}")
print(f"live-reference-full: {len(regex_java_char_cases)} Java character escape queries match columns, dataset, and count")
regex_java_char_error_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_char_escape_errors_queries.tsv")
regex_java_char_error_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_char_escape_errors_oracle.jsonl")
with open(regex_java_char_error_manifest, encoding="utf-8") as manifest:
    regex_java_char_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(regex_java_char_error_captures, encoding="utf-8") as captures:
    expected_regex_java_char_errors = [json.loads(line) for line in captures]
if len(regex_java_char_error_cases) != len(expected_regex_java_char_errors):
    raise SystemExit("Java character escape error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(regex_java_char_error_cases, expected_regex_java_char_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live Java character escape error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java character escape error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(regex_java_char_error_cases)} Java character escape errors match message and position")
regex_java_predefined_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_predefined_classes_queries.tsv")
regex_java_predefined_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_predefined_classes_oracle.jsonl")
with open(regex_java_predefined_manifest, encoding="utf-8") as manifest:
    regex_java_predefined_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_predefined_captures, encoding="utf-8") as captures:
    expected_regex_java_predefined = [json.loads(line) for line in captures]
if len(regex_java_predefined_cases) != len(expected_regex_java_predefined):
    raise SystemExit("Java predefined class manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_predefined_cases, expected_regex_java_predefined):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java predefined class mismatch for {name} field {field}")
print(f"live-reference-full: {len(regex_java_predefined_cases)} Java predefined class queries match columns, dataset, and count")
regex_java_predefined_error_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_predefined_class_errors_queries.tsv")
regex_java_predefined_error_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_predefined_class_errors_oracle.jsonl")
with open(regex_java_predefined_error_manifest, encoding="utf-8") as manifest:
    regex_java_predefined_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(regex_java_predefined_error_captures, encoding="utf-8") as captures:
    expected_regex_java_predefined_errors = [json.loads(line) for line in captures]
if len(regex_java_predefined_error_cases) != len(expected_regex_java_predefined_errors):
    raise SystemExit("Java predefined class error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(regex_java_predefined_error_cases, expected_regex_java_predefined_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live Java predefined class error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java predefined class error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(regex_java_predefined_error_cases)} Java predefined class errors match message and position")
regex_java_remaining_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_remaining_flags_queries.tsv")
regex_java_remaining_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_remaining_flags_oracle.jsonl")
with open(regex_java_remaining_manifest, encoding="utf-8") as manifest:
    regex_java_remaining_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_remaining_captures, encoding="utf-8") as captures:
    expected_regex_java_remaining = [json.loads(line) for line in captures]
if len(regex_java_remaining_cases) != len(expected_regex_java_remaining):
    raise SystemExit("Java remaining flag manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_remaining_cases, expected_regex_java_remaining):
    for marker, value in (("__CR__", "\r"), ("__LF__", "\n"), ("__NEL__", "\u0085"), ("__LS__", "\u2028"), ("__PS__", "\u2029")):
        sql = sql.replace(marker, value)
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java remaining flag mismatch for {name} field {field}")
print(f"live-reference-full: {len(regex_java_remaining_cases)} remaining Java flag queries match columns, dataset, and count")
regex_java_remaining_error_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_remaining_flag_errors_queries.tsv")
regex_java_remaining_error_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_remaining_flag_errors_oracle.jsonl")
with open(regex_java_remaining_error_manifest, encoding="utf-8") as manifest:
    regex_java_remaining_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(regex_java_remaining_error_captures, encoding="utf-8") as captures:
    expected_regex_java_remaining_errors = [json.loads(line) for line in captures]
if len(regex_java_remaining_error_cases) != len(expected_regex_java_remaining_errors):
    raise SystemExit("Java remaining flag error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(regex_java_remaining_error_cases, expected_regex_java_remaining_errors):
    for marker, value in (("__CR__", "\r"), ("__LF__", "\n"), ("__NEL__", "\u0085"), ("__LS__", "\u2028"), ("__PS__", "\u2029")):
        sql = sql.replace(marker, value)
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live Java remaining flag error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java remaining flag error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(regex_java_remaining_error_cases)} remaining Java flag errors match message and position")
regex_java_boundary_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_word_boundaries_queries.tsv")
regex_java_boundary_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_word_boundaries_oracle.jsonl")
with open(regex_java_boundary_manifest, encoding="utf-8") as manifest:
    regex_java_boundary_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_boundary_captures, encoding="utf-8") as captures:
    expected_regex_java_boundaries = [json.loads(line) for line in captures]
if len(regex_java_boundary_cases) != len(expected_regex_java_boundaries):
    raise SystemExit("Java word boundary manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_boundary_cases, expected_regex_java_boundaries):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java word boundary mismatch for {name} field {field}")
print(f"live-reference-full: {len(regex_java_boundary_cases)} Java word boundary queries match columns, dataset, and count")
regex_java_boundary_error_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_word_boundary_errors_queries.tsv")
regex_java_boundary_error_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_word_boundary_errors_oracle.jsonl")
with open(regex_java_boundary_error_manifest, encoding="utf-8") as manifest:
    regex_java_boundary_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(regex_java_boundary_error_captures, encoding="utf-8") as captures:
    expected_regex_java_boundary_errors = [json.loads(line) for line in captures]
if len(regex_java_boundary_error_cases) != len(expected_regex_java_boundary_errors):
    raise SystemExit("Java word boundary error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(regex_java_boundary_error_cases, expected_regex_java_boundary_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live Java word boundary error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java word boundary error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(regex_java_boundary_error_cases)} Java word boundary errors match message and position")
regex_java_global_anchor_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_global_anchor_queries.tsv")
regex_java_global_anchor_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_global_anchor_oracle.jsonl")
with open(regex_java_global_anchor_manifest, encoding="utf-8") as manifest:
    regex_java_global_anchor_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_global_anchor_captures, encoding="utf-8") as captures:
    expected_regex_java_global_anchors = [json.loads(line) for line in captures]
if len(regex_java_global_anchor_cases) != len(expected_regex_java_global_anchors):
    raise SystemExit("Java global anchor manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_global_anchor_cases, expected_regex_java_global_anchors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java global anchor mismatch for {name} field {field}")
print(f"live-reference-full: {len(regex_java_global_anchor_cases)} Java global anchor queries match columns, dataset, and count")
regex_java_global_anchor_error_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_global_anchor_errors_queries.tsv")
regex_java_global_anchor_error_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_global_anchor_errors_oracle.jsonl")
with open(regex_java_global_anchor_error_manifest, encoding="utf-8") as manifest:
    regex_java_global_anchor_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(regex_java_global_anchor_error_captures, encoding="utf-8") as captures:
    expected_regex_java_global_anchor_errors = [json.loads(line) for line in captures]
if len(regex_java_global_anchor_error_cases) != len(expected_regex_java_global_anchor_errors):
    raise SystemExit("Java global anchor error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(regex_java_global_anchor_error_cases, expected_regex_java_global_anchor_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live Java global anchor error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java global anchor error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(regex_java_global_anchor_error_cases)} Java global anchor errors match message and position")
regex_java_grapheme_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_grapheme_queries.tsv")
regex_java_grapheme_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_grapheme_oracle.jsonl")
with open(regex_java_grapheme_manifest, encoding="utf-8") as manifest:
    regex_java_grapheme_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_grapheme_captures, encoding="utf-8") as captures:
    expected_regex_java_graphemes = [json.loads(line) for line in captures]
if len(regex_java_grapheme_cases) != len(expected_regex_java_graphemes):
    raise SystemExit("Java grapheme manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_grapheme_cases, expected_regex_java_graphemes):
    for marker, value in (("__CR__", "\r"), ("__LF__", "\n"), ("__NEL__", "\u0085"), ("__LS__", "\u2028"), ("__PS__", "\u2029"), ("__NUL__", "\x00"), ("__SOH__", "\x01"), ("__FS__", "\x1c"), ("__GS__", "\x1d"), ("__RS__", "\x1e")):
        sql = sql.replace(marker, value)
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java grapheme mismatch for {name} field {field}")
print(f"live-reference-full: {len(regex_java_grapheme_cases)} Java grapheme queries match columns, dataset, and count")
scalar_like_manifest = os.path.join(os.environ["DIFF_H1"], "where_scalar_like_queries.tsv")
scalar_like_captures = os.path.join(os.environ["DIFF_H1"], "where_scalar_like_oracle.jsonl")
with open(scalar_like_manifest, encoding="utf-8") as manifest:
    scalar_like_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(scalar_like_captures, encoding="utf-8") as captures:
    expected_scalar_like = [json.loads(line) for line in captures]
if len(scalar_like_cases) != len(expected_scalar_like):
    raise SystemExit("scalar LIKE manifest and captures differ in length")
for (name, sql), expected in zip(scalar_like_cases, expected_scalar_like):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live scalar LIKE mismatch for {name} field {field}")
print(f"live-reference-full: {len(scalar_like_cases)} scalar LIKE and GEOHASH comparison queries match columns, dataset, and count")
scalar_like_error_manifest = os.path.join(os.environ["DIFF_H1"], "where_scalar_like_errors_queries.tsv")
scalar_like_error_captures = os.path.join(os.environ["DIFF_H1"], "where_scalar_like_errors_oracle.jsonl")
with open(scalar_like_error_manifest, encoding="utf-8") as manifest:
    scalar_like_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(scalar_like_error_captures, encoding="utf-8") as captures:
    expected_scalar_like_errors = [json.loads(line) for line in captures]
if len(scalar_like_error_cases) != len(expected_scalar_like_errors):
    raise SystemExit("scalar LIKE error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(scalar_like_error_cases, expected_scalar_like_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live scalar LIKE error for {name}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live scalar LIKE error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(scalar_like_error_cases)} scalar LIKE errors match message and position")
regex_java_error_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_additional_errors_queries.tsv")
regex_java_error_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_additional_errors_oracle.jsonl")
with open(regex_java_error_manifest, encoding="utf-8") as manifest:
    regex_java_error_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_error_captures, encoding="utf-8") as captures:
    expected_regex_java_errors = [json.loads(line) for line in captures]
if len(regex_java_error_cases) != len(expected_regex_java_errors):
    raise SystemExit("additional Java regex error manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_error_cases, expected_regex_java_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live Java regex error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java regex error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(regex_java_error_cases)} additional Java regex errors match message and position")
regex_java_newline_manifest = os.path.join(os.environ["DIFF_H1"], "regex_java_newline_queries.tsv")
regex_java_newline_captures = os.path.join(os.environ["DIFF_H1"], "regex_java_newline_oracle.jsonl")
with open(regex_java_newline_manifest, encoding="utf-8") as manifest:
    regex_java_newline_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regex_java_newline_captures, encoding="utf-8") as captures:
    expected_regex_java_newline = [json.loads(line) for line in captures]
if len(regex_java_newline_cases) != len(expected_regex_java_newline):
    raise SystemExit("Java regex newline manifest and captures differ in length")
for (name, sql), expected in zip(regex_java_newline_cases, expected_regex_java_newline):
    sql = sql.replace("__LF__", "\n")
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live Java regex newline anchor mismatch for {name} field {field}")
print(f"live-reference-full: {len(regex_java_newline_cases)} Java regex newline anchors match columns, dataset, and count")
regexp_replace_manifest = os.path.join(os.environ["DIFF_H1"], "regexp_replace_queries.tsv")
regexp_replace_captures = os.path.join(os.environ["DIFF_H1"], "regexp_replace_oracle.jsonl")
with open(regexp_replace_manifest, encoding="utf-8") as manifest:
    regexp_replace_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regexp_replace_captures, encoding="utf-8") as captures:
    expected_regexp_replace = [json.loads(line) for line in captures]
if len(regexp_replace_cases) != len(expected_regexp_replace):
    raise SystemExit("regexp_replace manifest and captures differ in length")
for (name, sql), expected in zip(regexp_replace_cases, expected_regexp_replace):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live regexp_replace mismatch for {name} field {field}")
print(f"live-reference-full: {len(regexp_replace_cases)} regexp_replace queries match columns, dataset, and count")
regexp_replace_error_manifest = os.path.join(os.environ["DIFF_H1"], "regexp_replace_errors_queries.tsv")
regexp_replace_error_captures = os.path.join(os.environ["DIFF_H1"], "regexp_replace_errors_oracle.jsonl")
with open(regexp_replace_error_manifest, encoding="utf-8") as manifest:
    regexp_replace_error_cases = [line.rstrip("\n").split("\t", 1) for line in manifest]
with open(regexp_replace_error_captures, encoding="utf-8") as captures:
    expected_regexp_replace_errors = [json.loads(line) for line in captures]
if len(regexp_replace_error_cases) != len(expected_regexp_replace_errors):
    raise SystemExit("regexp_replace error manifest and captures differ in length")
for (name, sql), expected in zip(regexp_replace_error_cases, expected_regexp_replace_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live regexp_replace error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position", "errorPos"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live regexp_replace error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(regexp_replace_error_cases)} regexp_replace errors match message and position")
where_regex_error_manifest = os.path.join(os.environ["DIFF_H1"], "where_regex_invalid_patterns_queries.tsv")
where_regex_error_captures = os.path.join(os.environ["DIFF_H1"], "where_regex_invalid_patterns_oracle.jsonl")
with open(where_regex_error_manifest, encoding="utf-8") as manifest:
    where_regex_error_cases = [line.rstrip("\n").split("\t", 3) for line in manifest]
with open(where_regex_error_captures, encoding="utf-8") as captures:
    expected_where_regex_errors = [json.loads(line) for line in captures]
if len(where_regex_error_cases) != len(expected_where_regex_errors):
    raise SystemExit("WHERE regex error manifest and captures differ in length")
for (name, sql, _, _), expected in zip(where_regex_error_cases, expected_where_regex_errors):
    url = http + "?" + urllib.parse.urlencode({"query": sql})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
            if "error" not in payload:
                raise SystemExit(f"expected live QuestDB WHERE regex error for {name}: {response.status}")
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live WHERE regex error mismatch for {name} field {field}")
print(f"live-reference-errors: {len(where_regex_error_cases)} WHERE regex errors match message and position")
symbol_subquery_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_symbol_in_subqueries_oracle.jsonl"), encoding="utf-8")]
for expected in symbol_subquery_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live SYMBOL IN subquery mismatch for {expected['case']} field {field}")
print(f"live-reference-full: {len(symbol_subquery_captures)} SYMBOL IN/NOT IN subqueries match columns, dataset, and count")
symbol_subquery_error_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_symbol_in_subqueries_errors_oracle.jsonl"), encoding="utf-8")]
for expected in symbol_subquery_error_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live SYMBOL IN subquery error mismatch for {expected['case']} field {field}")
print(f"live-reference-errors: {len(symbol_subquery_error_captures)} SYMBOL IN subquery errors match message and position")
outer_subquery_error_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_in_subquery_rejected_outer_types_oracle.jsonl"), encoding="utf-8")]
for expected in outer_subquery_error_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live unsupported outer IN subquery mismatch for {expected['case']} field {field}")
print(f"live-reference-errors: {len(outer_subquery_error_captures)} unsupported outer IN subquery types match message and position")
remaining_outer_subquery_errors = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_in_subquery_remaining_outer_types_oracle.jsonl"), encoding="utf-8")]
for expected in remaining_outer_subquery_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live remaining outer IN subquery mismatch for {expected['case']} field {field}")
print(f"live-reference-errors: {len(remaining_outer_subquery_errors)} remaining outer IN subquery types match message and position")
scalar_cursor_errors = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_in_cursor_scalar_errors_oracle.jsonl"), encoding="utf-8")]
for expected in scalar_cursor_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live scalar IN cursor error mismatch for {expected['case']} field {field}")
print(f"live-reference-errors: {len(scalar_cursor_errors)} scalar IN cursor errors match message and position")
projection_cursor_errors = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_in_cursor_projection_errors_oracle.jsonl"), encoding="utf-8")]
for expected in projection_cursor_errors:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live scalar SELECT cursor error mismatch for {expected['case']} field {field}")
print(f"live-reference-errors: {len(projection_cursor_errors)} SELECT scalar cursor errors match message and position")
temporal_cast_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_temporal_cast_comparison_oracle.jsonl"), encoding="utf-8")]
for expected in temporal_cast_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["sql"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected["response"].get(field):
            raise SystemExit(f"live temporal cast comparison mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x['response'] for x in temporal_cast_captures)} temporal cast queries and {sum('error' in x['response'] for x in temporal_cast_captures)} errors match captured columns, values, count, and errors")
numeric_string_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_numeric_string_comparison_oracle.jsonl"), encoding="utf-8")]
for expected in numeric_string_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live numeric/string comparison mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in numeric_string_captures)} numeric/string comparison queries and {sum('error' in x for x in numeric_string_captures)} errors match captured columns, values, count, and errors")
abs_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_abs_text_oracle.jsonl"), encoding="utf-8")]
for expected in abs_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live ABS text conversion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in abs_text_captures)} ABS text queries and {sum('error' in x for x in abs_text_captures)} errors match captured columns, values, count, and errors")
sqrt_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_sqrt_text_oracle.jsonl"), encoding="utf-8")]
for expected in sqrt_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live SQRT text conversion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in sqrt_text_captures)} SQRT text queries and {sum('error' in x for x in sqrt_text_captures)} errors match captured columns, values, count, and errors")
round_sign_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_round_sign_text_oracle.jsonl"), encoding="utf-8")]
for expected in round_sign_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live ROUND/SIGN text conversion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in round_sign_text_captures)} ROUND/SIGN text queries and {sum('error' in x for x in round_sign_text_captures)} errors match captured columns, values, count, and errors")
floor_ceil_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_floor_ceil_text_oracle.jsonl"), encoding="utf-8")]
for expected in floor_ceil_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live FLOOR/CEIL text conversion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in floor_ceil_text_captures)} FLOOR/CEIL text queries and {sum('error' in x for x in floor_ceil_text_captures)} errors match captured columns, values, count, and errors")
sin_cos_tan_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_sin_cos_tan_text_oracle.jsonl"), encoding="utf-8")]
for expected in sin_cos_tan_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live SIN/COS/TAN text conversion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in sin_cos_tan_text_captures)} SIN/COS/TAN text queries and {sum('error' in x for x in sin_cos_tan_text_captures)} errors match captured columns, values, count, and errors")
inverse_trig_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_inverse_trig_text_oracle.jsonl"), encoding="utf-8")]
for expected in inverse_trig_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live inverse trig text conversion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in inverse_trig_text_captures)} inverse trig text queries and {sum('error' in x for x in inverse_trig_text_captures)} errors match captured columns, values, count, and errors")
angle_trig_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_angle_trig_text_oracle.jsonl"), encoding="utf-8")]
for expected in angle_trig_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"DEGREES/RADIANS/COT text conversion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in angle_trig_text_captures)} DEGREES/RADIANS/COT text queries and {sum('error' in x for x in angle_trig_text_captures)} errors match captured columns, values, count, and errors")
atan2_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_atan2_text_oracle.jsonl"), encoding="utf-8")]
for expected in atan2_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"ATAN2 text conversion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in atan2_text_captures)} ATAN2 text queries and {sum('error' in x for x in atan2_text_captures)} errors match captured columns, values, count, and errors")
power_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_power_text_oracle.jsonl"), encoding="utf-8")]
for expected in power_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"POWER text conversion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in power_text_captures)} POWER text queries and {sum('error' in x for x in power_text_captures)} errors match captured columns, values, count, and errors")
market_numeric_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_market_numeric_text_oracle.jsonl"), encoding="utf-8")]
for expected in market_numeric_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"market numeric text conversion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in market_numeric_text_captures)} market numeric text queries and {sum('error' in x for x in market_numeric_text_captures)} errors match captured columns, values, count, and errors")
weighted_numeric_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "weighted_numeric_text_oracle.jsonl"), encoding="utf-8")]
for expected in weighted_numeric_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"weighted numeric text mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in weighted_numeric_text_captures)} VWAP/weighted aggregate text queries and {sum('error' in x for x in weighted_numeric_text_captures)} errors match captured columns, values, count, and errors")
aggregate_literal_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "aggregate_numeric_literals_oracle.jsonl"), encoding="utf-8")]
for expected in aggregate_literal_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"numeric aggregate literal mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in aggregate_literal_captures)} numeric aggregate literal queries and {sum('error' in x for x in aggregate_literal_captures)} errors match captured columns, values, count, and errors")
aggregate_expression_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "aggregate_numeric_expressions_oracle.jsonl"), encoding="utf-8")]
for expected in aggregate_expression_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"numeric aggregate expression mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in aggregate_expression_captures)} numeric aggregate expression queries and {sum('error' in x for x in aggregate_expression_captures)} errors match captured columns, values, count, and errors")
aggregate_special_expression_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "aggregate_special_expressions_oracle.jsonl"), encoding="utf-8")]
for expected in aggregate_special_expression_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position", "errorPos"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"special aggregate expression mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in aggregate_special_expression_captures)} specialized aggregate expression queries and {sum('error' in x for x in aggregate_special_expression_captures)} errors match captured columns, values, count, and errors")
aggregate_distinct_h2_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H2"], "aggregate_distinct_grouping_oracle.jsonl"), encoding="utf-8")]
for expected in aggregate_distinct_h2_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position", "errorPos"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"H2 distinct aggregate grouping mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in aggregate_distinct_h2_captures)} H2 distinct aggregate grouping queries and {sum('error' in x for x in aggregate_distinct_h2_captures)} errors match captured columns, values, count, and errors")
grouped_scalar_projection_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H2"], "grouped_scalar_projections_oracle.jsonl"), encoding="utf-8")]
for expected in grouped_scalar_projection_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position", "errorPos"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"grouped scalar projection mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in grouped_scalar_projection_captures)} grouped scalar projections and {sum('error' in x for x in grouped_scalar_projection_captures)} errors match captured columns, values, count, and errors")
extended_grouped_scalar_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H2"], "grouped_scalar_projections_extended_oracle.jsonl"), encoding="utf-8")]
for expected in extended_grouped_scalar_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position", "errorPos"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"extended grouped scalar projection mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in extended_grouped_scalar_captures)} extended grouped scalar projections and {sum('error' in x for x in extended_grouped_scalar_captures)} errors match captured columns, values, count, and errors")
switch_nested_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "switch_nested_oracle.jsonl"), encoding="utf-8")]
for expected in switch_nested_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position", "errorPos"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"nested switch mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in switch_nested_captures)} nested switch results and {sum('error' in x for x in switch_nested_captures)} errors match captured columns, values, count, and errors")
case_scalar_coercion_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "case_scalar_coercions_oracle.jsonl"), encoding="utf-8")]
for expected in case_scalar_coercion_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position", "errorPos"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"CASE scalar coercion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in case_scalar_coercion_captures)} CASE scalar coercion results and {sum('error' in x for x in case_scalar_coercion_captures)} errors match captured columns, values, count, and errors")
case_result_type_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "case_result_type_paths_oracle.jsonl"), encoding="utf-8")]
for expected in case_result_type_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position", "errorPos"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"CASE result type path mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in case_result_type_captures)} CASE result type path results and {sum('error' in x for x in case_result_type_captures)} errors match captured columns, values, count, and errors")
grouped_case_operand_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "case_grouped_condition_operands_oracle.jsonl"), encoding="utf-8")]
for expected in grouped_case_operand_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position", "errorPos"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"grouped CASE condition operand mismatch for {expected['query']} field {field}")
print(f"live-reference: {len(grouped_case_operand_captures)} grouped CASE condition operands match captured columns, values, count, and errors")
log_exp_text_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_log_exp_text_oracle.jsonl"), encoding="utf-8")]
for expected in log_exp_text_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    for field in ("columns", "dataset", "count", "error", "position"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"LN/LOG/EXP text conversion mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in log_exp_text_captures)} LN/LOG/EXP text queries and {sum('error' in x for x in log_exp_text_captures)} errors match captured columns, values, count, and errors")
limit0_subquery_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_in_subquery_limit0_oracle.jsonl"), encoding="utf-8")]
for expected in limit0_subquery_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    fields = ("error", "position") if "error" in expected else ("columns", "dataset", "count")
    for field in fields:
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live LIMIT 0 IN cursor mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' in x for x in limit0_subquery_captures)} LIMIT 0 cursor errors and {sum('error' not in x for x in limit0_subquery_captures)} valid cursor result match")
projection_subquery_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_in_subquery_projection_oracle.jsonl"), encoding="utf-8")]
for expected in projection_subquery_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    try:
        with urllib.request.urlopen(url) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        payload = json.load(error)
    fields = ("error", "position") if "error" in expected else ("columns", "dataset", "count")
    for field in fields:
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live SELECT projection IN cursor mismatch for {expected['case']} field {field}")
print(f"live-reference: {sum('error' not in x for x in projection_subquery_captures)} SELECT cursor projections and {sum('error' in x for x in projection_subquery_captures)} projection errors match")
projection_header_captures = [json.loads(line) for line in open(os.path.join(os.environ["DIFF_H1"], "where_in_subquery_projection_headers_oracle.jsonl"), encoding="utf-8")]
for expected in projection_header_captures:
    url = http + "?" + urllib.parse.urlencode({"query": expected["query"]})
    with urllib.request.urlopen(url) as response:
        payload = json.load(response)
    for field in ("columns", "dataset", "count"):
        if payload.get(field) != expected.get(field):
            raise SystemExit(f"live SELECT cursor projection header mismatch for {expected['case']} field {field}")
print(f"live-reference-full: {len(projection_header_captures)} aliasless SELECT cursor headers match columns, dataset, and count")
PY
else
  echo "live-reference: NOT RUNNING at $HTTP"
  echo "compared only against captured output from QuestDB 10.1.0; this is not a live differential run"
fi
