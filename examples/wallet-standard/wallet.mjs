// The only feature invoked here is standard:connect.
export function discover(target, update) {
    const wallets = new Set();
    function register(...candidates) {
        const added = candidates.filter(w => !wallets.has(w) &&
            w.chains?.some(c => c.startsWith('solana:')) &&
            typeof w.features?.['standard:connect']?.connect === 'function');
        for (const w of added) wallets.add(w);
        update([...wallets]);
        return () => {
            for (const w of added) wallets.delete(w);
            update([...wallets]);
        };
    }
    const detail = Object.freeze({ register });
    target.addEventListener('wallet-standard:register-wallet', event => event.detail(detail));
    target.dispatchEvent(new CustomEvent('wallet-standard:app-ready', { detail }));
}

export async function connect(wallet) {
    const { accounts } = await wallet.features['standard:connect'].connect();
    return accounts.filter(a => a.chains.includes('solana:mainnet') &&
        /^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(a.address)).map(a => a.address);
}

export function previewTransaction(bytes) {
    if (!(bytes instanceof Uint8Array) || !bytes.length) throw new RangeError('Expected a Solana transaction');
    const v1 = bytes[0] === 0x81;
    const count = bytes[v1 ? 1 : 0];
    const start = v1 ? bytes.length - count * 64 : 1;
    const end = start + count * 64;
    const header = v1 ? 1 : end + Number(bytes[end] === 0x80);
    if (!count || bytes.length > (v1 ? 4096 : 1232) || start < (v1 ? 42 : 1) || bytes[header] !== count) {
        throw new RangeError('Invalid Solana signature slots');
    }
    // A custom URL may be handled by another app. Clear all outer signatures
    // without modifying the dApp's Buffer. Instruction data stays public.
    const packet = new Uint8Array(bytes);
    packet.fill(0, start, end);
    return 'solanaclear://preview?transaction=' + encodeURIComponent(btoa(String.fromCharCode(...packet)));
}
