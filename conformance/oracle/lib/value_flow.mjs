// sRFC 41 v2 data lives alongside each Codama display. The Rust loader checks
// these account and argument names against the final, derived instruction.
import assert from 'node:assert/strict';

const WSOL = 'So11111111111111111111111111111111111111112';
const balance = { kind: 'balanceAmountNode' };
const amount = (argument = 'amount') => ({ kind: 'argumentAmountNode', argument });
const fixed = (symbol) => ({ kind: 'fixedTokenNode', symbol });
const mint = { kind: 'accountMintTokenNode', fallbackAccount: 'mint' };
const accountRef = (name) => ({ kind: 'accountRefNode', name });
const rule = (name, condition) => ({ target: accountRef(name), condition });
const hide = (...rules) => ({ kind: 'hideConditionsNode', rules });
const sol = (account, value = amount()) => ({
    kind: 'valueFlowPortNode',
    valueKind: 'native',
    account,
    amount: value,
    token: fixed('native'),
});
const spl = (account, value = amount(), token = mint) => ({
    kind: 'valueFlowPortNode',
    valueKind: 'splToken',
    account,
    amount: value,
    token,
});

function associations(account, owner) {
    return {
        mintAssociation: { kind: 'mintAssociationNode', account, mint: 'mint' },
        ownerAssociation: { kind: 'ownerAssociationNode', account, owner },
    };
}

export function addValueFlow(program) {
    function attach(name, inputs, outputs, metadata = {}) {
        const ix = program.instructions.find((i) => i.name === name);
        assert.ok(ix, `missing ${program.name}.${name}`);
        (ix.plugins ??= []).push({
            kind: 'pluginNode',
            name: 'srfc41.valueFlow',
            payload: { version: 2, inputs, outputs, ...metadata },
        });
    }

    if (program.name === 'system') {
        for (const name of ['transferSol', 'transferSolWithSeed']) {
            attach(name, [sol('source')], [sol('destination')]);
        }
        // Keep account creation visible, including the owner program and
        // funding. Prefunded accounts have no known post-create balance.
        for (const [name, arg] of [
            ['createAccount', 'lamports'],
            ['createAccountWithSeed', 'amount'],
        ]) {
            attach(name, [], [], {
                accountResets: [
                    {
                        kind: 'accountResetNode',
                        account: 'newAccount',
                        valueKind: 'native',
                        resetValue: amount(arg),
                    },
                ],
            });
        }
    }

    if (program.name === 'associatedTokenAccount') {
        const account = 'associatedTokenAccount';
        for (const name of ['create', 'createIdempotent', 'createLegacy', 'createWithArgs']) {
            const conditional = name === 'createIdempotent' || name === 'createWithArgs';
            const marker = spl(account, { kind: 'literalAmountNode', value: 0 }, { kind: 'nullTokenNode' });
            attach(name, [], [marker], {
                accountResets: [
                    {
                        kind: 'accountResetNode',
                        account,
                        valueKind: 'splToken',
                        token: mint,
                        requirePreBalanceZero: conditional,
                    },
                    {
                        kind: 'accountResetNode',
                        account,
                        valueKind: 'native',
                        requireNativePreBalanceZero: true,
                    },
                ],
                ...associations(account, accountRef('wallet')),
                hideConditions: hide(rule(account, 'accountUsedElsewhere'), rule('wallet', 'isSigner')),
            });
        }
    }

    if (program.name === 'token' || program.name === 'token2022') {
        for (const name of ['initializeAccount', 'initializeAccount2', 'initializeAccount3']) {
            const owner =
                name === 'initializeAccount'
                    ? accountRef('owner')
                    : { kind: 'argumentRefNode', path: 'owner' };
            attach(name, [], [], associations('account', owner));
        }
    }

    // Only the original Token program guarantees a fee-free checked transfer.
    // The Token-2022 native mint also differs from the original WSOL mint.
    if (program.name !== 'token') return;
    attach('transferChecked', [spl('source')], [spl('destination')]);
    attach('syncNative', [sol('account', balance)], [spl('account', balance, fixed(WSOL))]);
    const closing = (account) => ({
        ...spl(account, balance, { kind: 'accountMintTokenNode', account: 'account' }),
        activeWhen: [{ kind: 'mintPredicate', mint: WSOL }],
    });
    attach('closeAccount', [closing('account')], [closing('destination')], {
        hideConditions: hide(rule('account', 'createdInTransaction'), rule('destination', 'isSigner')),
    });
}
