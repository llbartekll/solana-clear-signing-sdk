import { test } from 'node:test';
import assert from 'node:assert/strict';
import { verify } from 'node:crypto';
import { readJson, decodeBase58, messageBytes } from './lib/rpc_snapshots.mjs';

const bytes = value => Buffer.from(decodeBase58(value));

test('mainnet replay signatures match the exact legacy or v0 message', () => {
    const seen = new Set();
    for (const replay of readJson(new URL('../captures/mainnet-replays.json', import.meta.url))) {
        const { signatures, message } = replay.transaction;
        assert.equal(signatures.length, message.header.numRequiredSignatures);
        assert.ok(signatures.length && !seen.has(signatures[0]));
        seen.add(signatures[0]);
        const data = messageBytes(replay);
        for (const [i, signature] of signatures.entries()) {
            const key = Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), bytes(message.accountKeys[i])]);
            assert.ok(verify(null, data, { key, type: 'spki', format: 'der' }, bytes(signature)), signature);
        }
    }
    assert.equal(seen.size, 18);
});
