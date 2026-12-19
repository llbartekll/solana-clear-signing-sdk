import { test } from 'node:test';
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
import { discover, connect, previewTransaction } from './wallet.mjs';

test('registration, mainnet filtering and removal only use standard:connect', async () => {
    const target = new EventTarget();
    const address = '1'.repeat(32);
    let list, unregister, connections = 0;
    const wallet = {
        chains: ['solana:mainnet'],
        features: {
            'standard:connect': { async connect() {
                connections++;
                return { accounts: [{ address, chains: ['solana:mainnet'] },
                    { address, chains: ['solana:devnet'] }, { address: 'invalid', chains: ['solana:mainnet'] }] };
            } },
            'solana:signTransaction': { signTransaction() { assert.fail(); } },
        },
    };
    target.addEventListener('wallet-standard:app-ready', e => { unregister = e.detail.register(wallet); });
    discover(target, wallets => { list = wallets; });
    assert.equal(connections, 0);
    assert.deepEqual(list, [wallet]);
    target.dispatchEvent(new CustomEvent('wallet-standard:register-wallet', {
        detail: api => api.register(wallet, { chains: ['ethereum:1'] }),
    }));
    assert.equal(list.length, 1);
    assert.deepEqual(await connect(list[0]), [address]);
    assert.equal(connections, 1);
    unregister();
    assert.deepEqual(list, []);
});

test('previews retain exact messages and clear all signature slots on a copy', () => {
    const captures = new URL('../../conformance/captures/jupiter-mainnet.json', import.meta.url);
    const { cases } = JSON.parse(readFileSync(captures));
    for (const entry of cases) {
        const original = Buffer.from(entry.wire, 'base64');
        const url = new URL(previewTransaction(original));
        assert.equal(url.host, 'preview');
        assert.equal(original.toString('base64'), entry.wire);
        const v1 = entry.version === 1;
        const count = original[v1 ? 1 : 0];
        const start = v1 ? original.length - 64 * count : 1;
        original.fill(0, start, start + count * 64);
        assert.equal(url.searchParams.get('transaction'), original.toString('base64'));
    }
});

test('rejects missing signature slots and oversized packets', () => {
    const v1 = new Uint8Array(4096);
    v1.set([0x81, 1]);
    assert.equal(atob(new URL(previewTransaction(v1)).searchParams.get('transaction')).length, 4096);
    const over = new Uint8Array(4097);
    over.set([0x81, 1]);
    for (const bad of [over, new Uint8Array(), new Uint8Array(1233), 'secret',
        Uint8Array.of(0x81, 2), Uint8Array.of(1, 0), Uint8Array.of(251, 255)]) {
        assert.throws(() => previewTransaction(bad));
    }
});
