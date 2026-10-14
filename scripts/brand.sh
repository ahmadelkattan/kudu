# Sourced by the scripts: every name comes from the binary (crates/brand), and no script types
# one, so a rename or the release build changes them everywhere at once.
#
#     source scripts/brand.sh
#     brand_load target/release/kudu     # sets BRAND_* (see `kudu brand`)
#     brand_env SIGN auto                # the product's env var SIGN (prefix from the brand), or "auto"
#     brand_export E2E_BIN /path         # exports the product's env var E2E_BIN
#
# A script that runs before anything is built builds first, then loads the names from
# target/<profile>/ (the only place a script may spell the binary's name).

brand_load() {
    local out
    out=$("$1" brand --shell) || {
        echo "cannot read the names from $1 (build it first)" >&2
        return 1
    }
    eval "$out"
}

brand_env() {
    local var="${BRAND_ENV_PREFIX:?run brand_load first}$1"
    printf '%s' "${!var:-${2:-}}"
}

brand_export() {
    export "${BRAND_ENV_PREFIX:?run brand_load first}$1=$2"
}
