#!/usr/bin/env node
/**
 * Deterministic POSIX ustar .tar packer & verifier for POS Desktop app payloads.
 * Zero external dependencies. Produces bit-for-bit identical archives for identical
 * inputs (sorted POSIX paths, mtime=0, uid=0, gid=0, normalized modes) so xdelta3
 * binary deltas stay minimal across releases.
 *
 * Usage:
 *   node scripts/pack-app-payload.mjs --src <dir> --out <file.tar>
 *   node scripts/pack-app-payload.mjs --verify <file.tar>
 */

import fs from "node:fs";
import path from "node:path";
import crypto from "node:crypto";

const BLOCK_SIZE = 512;
const APP_TARGETS = ["pos-desktop.exe", "bin/pos-cli.exe", "frontend", "migrations", "docs"];

function parseArgs(argv) {
  const args = {};
  for (let i = 2; i < argv.length; i += 1) {
    const key = argv[i];
    if (key === "--src" || key === "--out" || key === "--verify") {
      const value = argv[i + 1];
      if (!value || value.startsWith("--")) {
        throw new Error(`Missing value for ${key}`);
      }
      args[key.slice(2)] = value;
      i += 1;
    } else {
      throw new Error(`Unknown argument: ${key}`);
    }
  }
  return args;
}

function collectFiles(srcRoot) {
  const results = [];

  function walk(absPath, relPosix) {
    if (!fs.existsSync(absPath)) return;
    const stat = fs.statSync(absPath);
    if (stat.isFile()) {
      results.push({ absPath, relPosix, size: stat.size });
    } else if (stat.isDirectory()) {
      const entries = fs.readdirSync(absPath).sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
      for (const entry of entries) {
        walk(path.join(absPath, entry), `${relPosix}/${entry}`);
      }
    }
  }

  for (const target of APP_TARGETS) {
    walk(path.join(srcRoot, ...target.split("/")), target);
  }

  results.sort((a, b) => (a.relPosix < b.relPosix ? -1 : a.relPosix > b.relPosix ? 1 : 0));
  return results;
}

function splitTarPath(posixPath) {
  const fullBytes = Buffer.byteLength(posixPath, "utf8");
  if (fullBytes <= 100) {
    return { name: posixPath, prefix: "" };
  }
  // Split at the rightmost '/' that keeps name <= 100 bytes and prefix <= 155 bytes.
  let splitIdx = -1;
  for (let i = 0; i < posixPath.length; i += 1) {
    if (posixPath[i] === "/") {
      const prefix = posixPath.slice(0, i);
      const name = posixPath.slice(i + 1);
      if (Buffer.byteLength(prefix, "utf8") <= 155 && Buffer.byteLength(name, "utf8") <= 100) {
        splitIdx = i;
      }
    }
  }
  if (splitIdx === -1) {
    throw new Error(`Path too long for POSIX ustar header: ${posixPath}`);
  }
  return {
    prefix: posixPath.slice(0, splitIdx),
    name: posixPath.slice(splitIdx + 1),
  };
}

function writeString(buf, offset, length, str) {
  const bytes = Buffer.from(str, "utf8");
  if (bytes.length > length) {
    throw new Error(`Field overflow: "${str}" exceeds ${length} bytes`);
  }
  bytes.copy(buf, offset);
}

function writeOctal(buf, offset, length, value) {
  const str = value.toString(8).padStart(length - 1, "0") + "\0";
  if (str.length !== length) {
    throw new Error(`Octal overflow for value ${value} in ${length} bytes`);
  }
  buf.write(str, offset, length, "ascii");
}

function buildHeader(relPosix, size) {
  const header = Buffer.alloc(BLOCK_SIZE, 0);
  const { name, prefix } = splitTarPath(relPosix);
  const mode = relPosix.toLowerCase().endsWith(".exe") ? 0o100755 : 0o100644;

  writeString(header, 0, 100, name);
  writeOctal(header, 100, 8, mode);
  writeOctal(header, 108, 8, 0); // uid = 0
  writeOctal(header, 116, 8, 0); // gid = 0
  writeOctal(header, 124, 12, size);
  writeOctal(header, 136, 12, 0); // mtime = 0 (deterministic)
  header.fill(0x20, 148, 156); // checksum placeholder (spaces)
  header[156] = "0".charCodeAt(0); // regular file
  writeString(header, 257, 6, "ustar\0");
  writeString(header, 263, 2, "00");
  writeString(header, 345, 155, prefix);

  let checksum = 0;
  for (let i = 0; i < BLOCK_SIZE; i += 1) {
    checksum += header[i];
  }
  const chksumStr = checksum.toString(8).padStart(6, "0") + "\0 ";
  header.write(chksumStr, 148, 8, "ascii");
  return header;
}

function packPayload(srcDir, outFile) {
  const resolvedSrc = path.resolve(srcDir);
  if (!fs.existsSync(resolvedSrc)) {
    throw new Error(`Source directory does not exist: ${resolvedSrc}`);
  }
  const files = collectFiles(resolvedSrc);
  if (files.length === 0) {
    throw new Error(`No payload files found under: ${resolvedSrc}`);
  }

  fs.mkdirSync(path.dirname(path.resolve(outFile)), { recursive: true });
  const fd = fs.openSync(outFile, "w");
  const hash = crypto.createHash("sha256");
  let totalBytes = 0;

  function emit(buf) {
    fs.writeSync(fd, buf);
    hash.update(buf);
    totalBytes += buf.length;
  }

  try {
    for (const file of files) {
      const header = buildHeader(file.relPosix, file.size);
      emit(header);
      const content = fs.readFileSync(file.absPath);
      if (content.length !== file.size) {
        throw new Error(`File size changed during packing: ${file.relPosix}`);
      }
      emit(content);
      const remainder = file.size % BLOCK_SIZE;
      if (remainder !== 0) {
        emit(Buffer.alloc(BLOCK_SIZE - remainder, 0));
      }
    }
    // POSIX tar EOF marker: two 512-byte zero blocks.
    emit(Buffer.alloc(BLOCK_SIZE * 2, 0));
  } finally {
    fs.closeSync(fd);
  }

  const sha256 = hash.digest("hex");
  console.log(
    JSON.stringify({
      ok: true,
      files: files.length,
      size: totalBytes,
      sha256,
      out: path.resolve(outFile),
    }),
  );
}

function readOctal(buf, offset, length) {
  const raw = buf
    .subarray(offset, offset + length)
    .toString("ascii")
    .replace(/\0.*$/, "")
    .trim();
  if (!raw) return 0;
  return Number.parseInt(raw, 8);
}

function verifyTar(tarFile) {
  const resolved = path.resolve(tarFile);
  if (!fs.existsSync(resolved)) {
    throw new Error(`Tar file does not exist: ${resolved}`);
  }
  const fd = fs.openSync(resolved, "r");
  const stat = fs.fstatSync(fd);
  if (stat.size === 0 || stat.size % BLOCK_SIZE !== 0) {
    fs.closeSync(fd);
    throw new Error(`Invalid tar size (not a non-zero multiple of 512): ${stat.size}`);
  }

  const headerBuf = Buffer.alloc(BLOCK_SIZE);
  let pos = 0;
  let fileCount = 0;
  let sawEof = false;

  try {
    while (pos < stat.size) {
      const bytesRead = fs.readSync(fd, headerBuf, 0, BLOCK_SIZE, pos);
      if (bytesRead !== BLOCK_SIZE) {
        throw new Error(`Truncated tar header at offset ${pos}`);
      }
      if (headerBuf.every((b) => b === 0)) {
        sawEof = true;
        break;
      }

      const magic = headerBuf.subarray(257, 263).toString("ascii");
      if (magic !== "ustar\0") {
        throw new Error(`Invalid ustar magic at offset ${pos}: ${JSON.stringify(magic)}`);
      }

      const storedChecksum = readOctal(headerBuf, 148, 8);
      let computed = 0;
      for (let i = 0; i < BLOCK_SIZE; i += 1) {
        computed += i >= 148 && i < 156 ? 0x20 : headerBuf[i];
      }
      if (storedChecksum !== computed) {
        throw new Error(`Header checksum mismatch at offset ${pos}`);
      }

      const fileSize = readOctal(headerBuf, 124, 12);
      const dataBlocks = Math.ceil(fileSize / BLOCK_SIZE) * BLOCK_SIZE;
      pos += BLOCK_SIZE + dataBlocks;
      if (pos > stat.size) {
        throw new Error(`Truncated file data extending beyond archive size`);
      }
      fileCount += 1;
    }
  } finally {
    fs.closeSync(fd);
  }

  if (!sawEof || fileCount === 0) {
    throw new Error(`Tar verification failed (sawEof=${sawEof}, fileCount=${fileCount})`);
  }

  console.log(JSON.stringify({ ok: true, files: fileCount, size: stat.size }));
}

const args = parseArgs(process.argv);
if (args.verify) {
  verifyTar(args.verify);
} else if (args.src && args.out) {
  packPayload(args.src, args.out);
} else {
  throw new Error("Usage: pack-app-payload.mjs --src <dir> --out <file.tar> | --verify <file.tar>");
}
