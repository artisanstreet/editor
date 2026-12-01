import { readdir, readFile, writeFile } from "node:fs/promises";
import { join, relative, sep } from "node:path";
import { crc32, deflateRawSync } from "node:zlib";
import { Data, Effect, pipe } from "effect";

class ZipError extends Data.TaggedError("ZipError")<{ readonly step: string; readonly path: string; readonly cause: unknown }> {}

const attempt = <A>(step: string, path: string, run: () => Promise<A>) =>
  Effect.tryPromise({ try: run, catch: (cause) => new ZipError({ step, path, cause }) });

const files_under = (dir: string): Effect.Effect<ReadonlyArray<string>, ZipError> =>
  pipe(
    attempt("list", dir, () => readdir(dir, { withFileTypes: true })),
    Effect.flatMap((entries) =>
      Effect.forEach(entries, (entry) =>
        entry.isDirectory() ? files_under(join(dir, entry.name)) : Effect.succeed([join(dir, entry.name)]),
      ),
    ),
    Effect.map((nested) => nested.flat()),
  );

const u16 = (value: number) => {
  const buffer = Buffer.alloc(2);
  buffer.writeUInt16LE(value);
  return buffer;
};

const u32 = (value: number) => {
  const buffer = Buffer.alloc(4);
  buffer.writeUInt32LE(value >>> 0);
  return buffer;
};

const dos_epoch = [u16(0), u16(33)];

type Packed = { readonly name: Buffer; readonly data: Buffer; readonly packed: Buffer; readonly crc: number };

const pack = (dir: string, path: string, data: Buffer): Packed => ({
  name: Buffer.from(relative(dir, path).split(sep).join("/")),
  data,
  packed: deflateRawSync(data),
  crc: crc32(data),
});

export const write_zip = (dir: string, name: string) =>
  Effect.gen(function* () {
    const target = join(dir, name);
    const paths = (yield* files_under(dir)).filter((path) => path !== target).sort();
    const entries = yield* Effect.forEach(paths, (path) =>
      Effect.map(attempt("read", path, () => readFile(path)), (data) => pack(dir, path, data)),
    );
    yield* attempt("write", target, () => writeFile(target, zip_bytes(entries)));
  });

const zip_bytes = (entries: ReadonlyArray<Packed>) => {
  const locals = entries.map((entry) =>
    Buffer.concat([
      u32(0x04034b50),
      u16(20),
      u16(0x0800),
      u16(8),
      ...dos_epoch,
      u32(entry.crc),
      u32(entry.packed.length),
      u32(entry.data.length),
      u16(entry.name.length),
      u16(0),
      entry.name,
      entry.packed,
    ]),
  );
  const offsets = locals.reduce<ReadonlyArray<number>>(
    (acc, local, index) => [...acc, (acc[index] ?? 0) + local.length],
    [0],
  );
  const central = entries.map((entry, index) =>
    Buffer.concat([
      u32(0x02014b50),
      u16(20),
      u16(20),
      u16(0x0800),
      u16(8),
      ...dos_epoch,
      u32(entry.crc),
      u32(entry.packed.length),
      u32(entry.data.length),
      u16(entry.name.length),
      u16(0),
      u16(0),
      u16(0),
      u16(0),
      u32(0),
      u32(offsets[index] ?? 0),
      entry.name,
    ]),
  );
  const central_size = central.reduce((sum, part) => sum + part.length, 0);
  const end = Buffer.concat([
    u32(0x06054b50),
    u16(0),
    u16(0),
    u16(entries.length),
    u16(entries.length),
    u32(central_size),
    u32(offsets[entries.length] ?? 0),
    u16(0),
  ]);
  return Buffer.concat([...locals, ...central, end]);
};
