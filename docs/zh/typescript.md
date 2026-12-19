# TypeScript API

**本地预览。** 这个 SDK 尚未发布到 npm。先在仓库里构建包含 WASM 的安装包。

```sh
cd typescript
npm ci
npm run build
npm pack
```

回到应用目录，运行 `npm install /path/to/metricraft-sdk-0.0.0-dev.tgz`。所需的 Rust 和 Node 工具见[构建说明](../../typescript/README.md)。请使用 ESM。浏览器端请将包内的 JS 和 WASM 文件放在同一个目录下，通过 HTTP 提供。
