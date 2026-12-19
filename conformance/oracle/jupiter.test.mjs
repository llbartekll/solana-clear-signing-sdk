import { test } from 'node:test';
import assert from 'node:assert/strict';
import { verify } from 'node:crypto';
import { readJson, decodeBase58, messageBytes } from './lib/rpc_snapshots.mjs';

const db = readJson(new URL('../captures/jupiter-mainnet.json', import.meta.url));
test('Jupiter mainnet packet signatures and resolved address order', () => {
    const seen = new Set();
    let missing = 0;
    for (const entry of db.cases) {
        const raw = Buffer.from(entry.wire, 'base64');
        const v1 = raw[0] === 129;
        const legacy = entry.version === 'legacy';
        const count = raw[v1 ? 1 : 0];
        const signatures = v1 ? raw.subarray(-64 * count) : raw.subarray(1, 1 + 64 * count);
        const message = v1 ? raw.subarray(0, -64 * count) : raw.subarray(1 + 64 * count);
        assert.equal(message[0], v1 ? 129 : legacy ? count : 128);
        assert.equal(count, message[legacy ? 0 : 1]);
        assert.equal(entry.version, v1 ? 1 : legacy ? 'legacy' : 0);
        assert.ok(count > 0 && !seen.has(entry.signature));
        seen.add(entry.signature);
        assert.deepEqual(signatures.subarray(0, 64), Buffer.from(decodeBase58(entry.signature)));
        const keys = v1 ? 42 : legacy ? 4 : 5;
        for (let i = 0; i < count; i++) {
            const start = keys + i * 32;
            const key = Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), message.subarray(start, start + 32)]);
            assert.ok(verify(null, message, { key, type: 'spki', format: 'der' },
                signatures.subarray(i * 64, i * 64 + 64)), entry.signature);
        }
        if (entry.historical) {
            assert.deepEqual(message, messageBytes(entry.historical));
            assert.deepEqual(entry.historical.meta.loadedAddresses, entry.loaded);
            assert.equal(entry.historical.transaction.signatures[0], entry.signature);
            assert.ok(entry.lookupTables.some(k => !db.tables[k]));
            missing++;
        }
        if (v1 || legacy) {
            assert.equal(entry.lookupTables.length, 0);
            continue;
        }
        // Independent reconstruction from the captured table bytes, checked
        // against the historical RPC metadata. That metadata is not signed.
        let pos = keys + message[4] * 32 + 32;
        function length() {
            const lo = message[pos++];
            return lo < 128 ? lo : (lo & 127) + 128 * message[pos++];
        }
        function take(n) {
            const slice = message.subarray(pos, pos + n);
            assert.equal(slice.length, n);
            pos += n;
            return slice;
        }
        const n = length();
        for (let i = 0; i < n; i++) {
            take(1);
            take(length());
            take(length());
        }
        assert.equal(length(), entry.lookupTables.length);
        const loaded = { writable: [], readonly: [] };
        for (const key of entry.lookupTables) {
            assert.deepEqual(take(32), Buffer.from(decodeBase58(key)));
            const table = db.tables[key];
            if (table) assert.equal(table.owner, 'AddressLookupTab1e1111111111111111111111111');
            const data = table && Buffer.from(table.data, 'base64');
            for (const role of ['writable', 'readonly']) {
                for (const index of take(length())) {
                    const offset = 56 + 32 * index;
                    if (!data) assert.ok(entry.historical);
                    loaded[role].push(data ? data.subarray(offset, offset + 32) : null);
                }
            }
        }
        assert.equal(pos, message.length);
        for (const role of ['writable', 'readonly']) {
            assert.equal(loaded[role].length, entry.loaded[role].length);
            loaded[role].forEach((value, i) => {
                if (value) assert.deepEqual(value, Buffer.from(decodeBase58(entry.loaded[role][i])));
            });
        }
    }
    assert.equal(seen.size, 100);
    assert.equal(missing, 9);
});
