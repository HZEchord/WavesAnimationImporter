# Release build without the paths of this computer in the program.
# Rust and the C compiler (ufbx) write source paths into it in two different ways, and the one of
# the C compiler is UTF-16, which an ordinary text search does not find.
$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RepoRoot

$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$RustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE ".rustup" }
$saved = @{ RUSTFLAGS = $env:RUSTFLAGS; CFLAGS = $env:CFLAGS }
try {
    # RUSTFLAGS replaces the flags of .cargo/config.toml, so crt-static has to be repeated.
    $env:RUSTFLAGS = "-C target-feature=+crt-static --remap-path-prefix=$CargoHome=cargo --remap-path-prefix=$RustupHome=rustup --remap-path-prefix=$RepoRoot=wai"
    $env:CFLAGS = "/d1trimfile:$CargoHome\"
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
} finally {
    $env:RUSTFLAGS = $saved.RUSTFLAGS
    $env:CFLAGS = $saved.CFLAGS
}
