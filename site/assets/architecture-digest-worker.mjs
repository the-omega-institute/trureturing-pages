import { sha256 } from "./architecture-core.mjs?v=history-v3";

self.onmessage = async ({data: {bytes, position}}) => {
  try {
    self.postMessage({position, digest: await sha256(bytes)});
  } catch {
    // The reader still owns the bytes and will verify them directly.
    self.postMessage({position, digest: null});
  }
};
