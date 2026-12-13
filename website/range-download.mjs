import { Sha256 } from './sha256.mjs';

const parallelRequests = 4;
const maxChunkSize = 512 * 1024;
const maxManifestSize = 64 * 1024;
const packagePath = /(?:^|\/)(?:releases|previews)\/v\d+\.\d+\.\d+(?:-[A-Za-z0-9]+(?:\.[A-Za-z0-9]+)*)?\/(QingzhouRemote-[A-Za-z0-9.-]+\.(?:exe|apk|zip))$/;
const strongETag = /^"[\x21\x23-\x7e\x80-\xff]*"$/;

export class RangeUnavailable extends Error {}

export function packageFilename(url, origin) {
  if (url.origin !== origin || !['https:', 'http:'].includes(url.protocol) ||
      url.username || url.password || url.search || url.hash) return null;
  return packagePath.exec(url.pathname)?.[1] ?? null;
}

async function readBytes(response, limit, onData, buffer) {
  if (!response.body) throw new Error('Missing response body');
  const bytes = buffer ?? new Uint8Array(limit);
  const reader = response.body.getReader();
  let length = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) return bytes.subarray(0, length);
      if (value.byteLength > limit - length) throw new Error('Response exceeded length limit');
      bytes.set(value, length);
      length += value.byteLength;
      onData?.(value.byteLength);
    }
  } catch (error) {
    await reader.cancel().catch(() => {});
    throw error;
  } finally {
    reader.releaseLock();
  }
}

function localFetch(url, options) {
  return fetch(url, { mode: 'same-origin', redirect: 'error', cache: 'no-store', ...options });
}

export async function readManifest(url) {
  const response = await localFetch(url);
  if (response.status !== 200) {
    await response.body?.cancel().catch(() => {});
    throw new Error('Manifest unavailable');
  }
  return new TextDecoder('utf-8', { fatal: true }).decode(await readBytes(response, maxManifestSize));
}

async function readRange(url, start, end, expectedSize, expectedETag, signal, onData, buffer) {
  const headers = { Range: 'bytes=' + start + '-' + end };
  if (expectedETag) headers['If-Range'] = expectedETag;
  const response = await localFetch(url, { headers, signal });
  try {
    if (!expectedETag && response.status === 200) throw new RangeUnavailable('Server ignored Range');
    if ([408, 502, 503, 504].includes(response.status)) throw new TransientFailure();
    if (response.status !== 206) throw new Error('Expected partial response');
    const range = /^bytes (\d+)-(\d+)\/(\d+)$/.exec(response.headers.get('Content-Range'));
    const size = Number(range?.[3]);
    if (!Number.isSafeInteger(size) || size <= end ||
        Number(range?.[1]) !== start || Number(range?.[2]) !== end ||
        (expectedSize !== undefined && size !== expectedSize)) throw new Error('Invalid Content-Range');
    const etag = response.headers.get('ETag');
    if (!expectedETag && !strongETag.test(etag)) throw new RangeUnavailable('No strong ETag');
    if (expectedETag && etag !== expectedETag) throw new Error('Package version changed');
    const encoding = response.headers.get('Content-Encoding');
    if (encoding && encoding.toLowerCase() !== 'identity') throw new Error('Encoded partial response');
    const length = end - start + 1;
    const providedLength = response.headers.get('Content-Length');
    if (providedLength !== null && (!/^\d+$/.test(providedLength) || Number(providedLength) !== length)) {
      throw new Error('Invalid Content-Length');
    }
    const bytes = await readBytes(response, length, onData, buffer);
    if (bytes.byteLength !== length) throw new TransientFailure('Incomplete range');
    return { bytes, size, etag };
  } catch (error) {
    await response.body?.cancel().catch(() => {});
    throw error;
  }
}

class TransientFailure extends Error {}

// Do not retry an origin, ETag, digest or range mismatch. Network interruptions
// cost at most one chunk per worker. Progress counts each byte only once.
async function fetchPart(entry, start, end, size, etag, signal, received) {
  const bytes = new Uint8Array(end - start + 1);
  let offset = 0;
  for (let attempt = 0; ; attempt++) {
    const task = new AbortController();
    const stop = () => task.abort(signal.reason);
    signal.throwIfAborted();
    signal.addEventListener('abort', stop, { once: true });
    let timer;
    const reset = () => {
      clearTimeout(timer);
      timer = setTimeout(() => task.abort(), 60000);
    };
    try {
      reset();
      await readRange(entry.url, start + offset, end, size, etag, task.signal, count => {
        reset();
        offset += count;
        received(count);
      }, bytes.subarray(offset));
      return { bytes };
    } catch (error) {
      signal.throwIfAborted();
      if (offset === bytes.length || attempt >= 3 || !(task.signal.aborted || error instanceof TypeError || error instanceof TransientFailure)) throw error;
    } finally {
      clearTimeout(timer);
      signal.removeEventListener('abort', stop);
    }
    await new Promise(resolve => setTimeout(resolve, 300 * (attempt + 1)));
  }
}

export async function saveRanges(entry, handle, signal, onProgress) {
  const controller = new AbortController();
  const cancel = () => controller.abort(signal.reason);
  signal.addEventListener('abort', cancel, { once: true });
  let writable;
  try {
    signal.throwIfAborted();
    const { size, etag } = await readRange(entry.url, 0, 0, entry.size, null, controller.signal);
    const chunkSize = Math.min(size <= 4 * 1024 * 1024 ? 128 * 1024 : maxChunkSize, Math.ceil(size / parallelRequests));
    writable = await handle.createWritable();
    const sha256 = new Sha256();
    let written = 0;
    let downloaded = 0;
    const received = count => {
      downloaded += count;
      onProgress(downloaded, size);
    };
    onProgress(downloaded, size);

    // A bounded sliding window keeps fast workers busy behind one slow chunk.
    // At most eight 512 KiB chunks are in flight or awaiting ordered verification.
    const chunkCount = Math.ceil(size / chunkSize);
    const ready = new Map();
    let next = 0;
    let writeIndex = 0;
    let wake;
    let failure;
    const schedule = () => {
      while (!failure && !controller.signal.aborted && next < chunkCount &&
             next < writeIndex + 2 * parallelRequests && next - writeIndex - ready.size < parallelRequests) {
        const index = next++;
        const start = index * chunkSize;
        fetchPart(entry, start, Math.min(size, start + chunkSize) - 1, size, etag, controller.signal, received)
          .then(({ bytes }) => {
            if (controller.signal.aborted) { wake?.(); return; }
            ready.set(index, bytes);
            wake?.();
            schedule();
          }, error => {
            failure ??= error;
            controller.abort();
            wake?.();
          });
      }
    };
    schedule();
    while (written < size) {
      signal.throwIfAborted();
      if (failure) throw failure;
      if (!ready.has(writeIndex)) {
        await new Promise(resolve => { wake = resolve; });
        wake = undefined;
        continue;
      }
      const bytes = ready.get(writeIndex);
      sha256.update(bytes);
      await writable.write(bytes);
      ready.delete(writeIndex++);
      written += bytes.byteLength;
      schedule();
    }
    if (sha256.hex() !== entry.sha256) throw new Error('Package SHA-256 mismatch');
    signal.throwIfAborted();
    await writable.close();
  } catch (error) {
    controller.abort();
    if (writable) await writable.abort().catch(() => {});
    throw error;
  } finally {
    signal.removeEventListener('abort', cancel);
  }
}
