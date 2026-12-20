# lazypeon

A command-line Battle.net client, built on
[openbnet](https://github.com/GloriousEggroll/openbnet).

Not affiliated with or endorsed by Blizzard Entertainment. Blizzard does not
allow third-party apps to connect to Battle.net: use it at your own risk.

## Building

```sh
cargo build --release
rustup target add x86_64-pc-windows-gnullvm
CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-clang \
  cargo build --release -p openbnet-gamelogin --target x86_64-pc-windows-gnullvm
```

The Windows helper needs [llvm-mingw](https://github.com/mstorsjo/llvm-mingw)
and must sit beside `lazypeon`.

## Usage

```
lazypeon auth --url | --token <ST> | --delete
lazypeon status --json
lazypeon list --json [--all] [--offline] [--refresh]
lazypeon info <product> --json
lazypeon install <product> [--base-path DIR | --path DIR] [--locale ptBR]
lazypeon update <product>
lazypeon repair <product>
lazypeon import <product> <folder>
lazypeon uninstall <product> [--keep-files]
lazypeon installed --json
lazypeon licenses <product> --json
lazypeon launch <product> --json [--offline] [--prefix DIR] [--license KEY]
```
