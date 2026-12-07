# TFM Parser

## Servidor

```powershell
cargo run --release -- serve
```

Abre [las claves](http://127.0.0.1:8091/get_keys) o [descarga el SWF](http://127.0.0.1:8091/game.swf).

## Sacar claves de un SWF local

```powershell
cargo run --release -- juego.swf --keys-file keys.json
```

Si tienes el contenedor `Transformice.swf`, extrae primero `juego.swf`:

```powershell
cargo run --release -- Transformice.swf --unpack juego.swf
```
