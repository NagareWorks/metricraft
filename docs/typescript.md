# TypeScript API

**Local preview.** Build the tarball in this checkout. It includes the WASM binary. The SDK is not published on npm.

```sh
cd typescript
npm ci
npm run build
npm pack
```

In your app, run `npm install /path/to/metricraft-sdk-0.0.0-dev.tgz`. See the [build requirements](../typescript/README.md) for the Rust and Node tools. Use ESM. Serve the package's JS and WASM files together over HTTP in a browser.
