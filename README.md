# TFM Parser

Transformice SWF parser in Rust.

## Run the server

```sh
cargo run --release -- serve
```

View the [keys](http://127.0.0.1:8091/get_keys) or download the [SWF](http://127.0.0.1:8091/game.swf).

## Extract keys from a local SWF

```sh
cargo run --release -- game.swf --keys-file keys.json
```

If you have the `Transformice.swf` container, unpack it first.

```sh
cargo run --release -- Transformice.swf --unpack game.swf
```
