import { Sha256 } from './sha256.mjs';

const parallelRequests = 4;
const maxChunkSize = 2 * 1024 * 1024;
const maxManifestSize = 64 * 1024;
const packagePath = /(?:^|\/)(?:releases|previews)\/v\d+\.\d+\.\d+(?:-[A-Za-z0-9]+(?:\.[A-Za-z0-9]+)*)?\/(QingzhouRemote-[A-Za-z0-9.-]+\.(?:exe|apk|zip))$/;
const strongETag = /^"[\x21\x23-\x7e\x80-\xff]*"$/;

export class RangeUnavailable extends Error {}

export function packageFilename(url, origin) {
  if (url.origin !== origin || !['https:', 'http:'].includes(url.protocol) ||
      url.username || url.password || url.search || url.hash) return null;
  return packagePath.exec(url.pathname)?.[1] ?? null;
}

async function readBytes(response, limit, onData) {
  if (!response.body) throw new Error('Missing response body');
  const bytes = new Uint8Array(limit);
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

async function readRange(url, start, end, expectedSize, expectedETag, signal, onData) {
  const headers = { Range: 'bytes=' + start + '-' + end };
  if (expectedETag) headers['If-Range'] = expectedETag;
  const response = await localFetch(url, { headers, signal });
  try {
    if (!expectedETag && response.status === 200) throw new RangeUnavailable('Server ignored Range');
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
    const bytes = await readBytes(response, length, onData);
    if (bytes.byteLength !== length) throw new Error('Incomplete range');
    return { bytes, size, etag };
  } catch (error) {
    await response.body?.cancel().catch(() => {});
    throw error;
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
    const chunkSize = Math.min(maxChunkSize, Math.ceil(size / parallelRequests));
    writable = await handle.createWritable();
    const sha256 = new Sha256();
    let written = 0;
    let downloaded = 0;
    const received = count => {
      downloaded += count;
      onProgress(downloaded, size);
    };
    onProgress(downloaded, size);

    // One batch caps the buffered payload at 8 MiB even if the first Range is slow.
    while (written < size) {
      const ranges = [];
      for (let start = written; ranges.length < parallelRequests && start < size; start += chunkSize) {
        const end = start + Math.min(chunkSize, size - start) - 1;
        ranges.push(readRange(entry.url, start, end, size, etag, controller.signal, received));
      }
      for (const { bytes } of await Promise.all(ranges)) {
        signal.throwIfAborted();
        sha256.update(bytes);
        await writable.write(bytes);
        written += bytes.byteLength;
      }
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
