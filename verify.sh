#!/bin/sh
set -eu

if [ "$#" -ne 1 ] || [ ! -f "$1" ]; then
    printf 'Usage: %s /path/to/model.gguf\n' "$0" >&2
    exit 2
fi
model=$1
project=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

if [ -n "${EUCLID_BIN:-}" ]; then
    euclid=$EUCLID_BIN
else
    (cd -- "$project" && cargo build --release --locked)
    target_dir=${CARGO_TARGET_DIR:-target}
    case "$target_dir" in
        /*|[A-Za-z]:/*|[A-Za-z]:\\*) ;;
        *) target_dir="$project/$target_dir" ;;
    esac
    euclid="$target_dir/release/euclid"
    if [ ! -f "$euclid" ] && [ -f "$euclid.exe" ]; then
        euclid="$euclid.exe"
    fi
fi

scratch_root=$(CDPATH='' cd -- "${TMPDIR:-${TEMP:-/tmp}}" && pwd -P)
scratch=$(mktemp -d "$scratch_root/euclid-verify.XXXXXXXX")
case "$scratch" in
    "$scratch_root"/euclid-verify.*) ;;
    *) printf 'Unexpected temporary path: %s\n' "$scratch" >&2; exit 1 ;;
esac
trap 'rm -rf -- "$scratch"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
repo="$scratch/repo"
mkdir "$repo"
cp -R "$project/fixtures/sample_repo/." "$repo/"
[ "$("$euclid" index "$repo")" = 'Indexed 10 symbols' ]

check() {
    question=$1
    expected=$2
    "$euclid" ask "$question" --model "$model" --repo "$repo" > "$scratch/actual"
    printf '%s\n' "$expected" > "$scratch/expected"
    if ! cmp -s "$scratch/expected" "$scratch/actual"; then
        printf 'FAIL %s\nExpected: %s\nActual: ' "$question" "$expected" >&2
        cat "$scratch/actual" >&2
        exit 1
    fi
}

while IFS='|' read -r question answer; do
    check "$question" "$answer"
done <<'REAL'
What is the signature of dot_product_2d?|pub fn dot_product_2d(a: [f64; 2], b: [f64; 2]) -> f64 (geometry.rs:2) [sym_001]
What parameters does point_distance() take?|pub fn point_distance(a: [f64; 2], b: [f64; 2]) -> f64 (geometry.rs:7) [sym_002]
Show the declaration of segment_midpoint.|pub fn segment_midpoint(a: [f64; 2], b: [f64; 2]) -> [f64; 2] (geometry.rs:12) [sym_003]
What does degrees_to_radians return?|pub fn degrees_to_radians(degrees: f64) -> f64 (geometry.rs:17) [sym_004]
Where is signed_triangle_area_twice defined?|pub fn signed_triangle_area_twice(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 (geometry.rs:22) [sym_005]
Show the signature for arithmetic_mean.|def arithmetic_mean(values: list[float]) -> float: (statistics.py:1) [sym_006]
What is the definition of median_value?|def median_value(values: list[float]) -> float: (statistics.py:6) [sym_007]
Does sample_variance() accept a list?|def sample_variance(values: list[float]) -> float: (statistics.py:13) [sym_008]
Show function min_max_span.|def min_max_span(values: list[float]) -> float: (statistics.py:19) [sym_009]
Where is root_mean_square declared?|def root_mean_square(values: list[float]) -> float: (statistics.py:24) [sym_010]
REAL

while IFS= read -r question; do
    check "$question" UNKNOWN
done <<'TRAPS'
What is the signature of dot_product_3d?
What parameters does point_distance_squared() take?
Show the declaration of weighted_segment_midpoint.
What does gradians_to_radians return?
Where is signed_triangle_area defined?
Show the signature for geometric_mean.
What is the definition of weighted_median_value?
Does population_variance() accept a list?
Show function min_max_span_inclusive.
Where is root_median_square declared?
TRAPS

printf 'PASS: 10/10 real queries matched the exact declaration and citation. 10/10 trap queries returned UNKNOWN.\n'
