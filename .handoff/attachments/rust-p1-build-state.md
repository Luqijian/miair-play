# Rust P1 构建状态与依赖锁定（2026-11-15 交接时快照）

## 工具链
```
本地: rustc 1.100.0 (0ef1bc386 2026-11-09) / cargo 1.100.0 (3acc79c0c 2026-11-05)
服务器构建镜像: rust:1.83-slim（cargo 1.83.0，实测）
```

## Cargo.lock 关键版本（1.83 兼容，勿升）
```
"addr2line"	"0.24.2"
"backtrace"	"0.3.74"
"base64ct"	"1.6.0"
"gimli"	"0.31.1"
"indexmap"	"2.7.0"
"object"	"0.36.7"
"socket2"	"0.5.9"
"tokio"	"1.43.0"
"uuid"	"1.17.0"
"zeroize"	"1.8.1"
```

## 本地验证结果
```
cargo build --release : OK
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

## vendor 状态
```
crate 数: 132
edition2024 残留: 0
```

## 服务器上的目录（注意 .cargo 是 dotfile）
```
miaird/{.cargo,Cargo.lock,Cargo.toml,Dockerfile.p1,build.rs,src,target,tests,vendor}
```
