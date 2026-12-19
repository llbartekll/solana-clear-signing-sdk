import assert from 'node:assert/strict';
import { isDeepStrictEqual } from 'node:util';
import { sha256, stringify } from './json.mjs';

export function deriveAta(root) {
    const create = root.program.instructions.find((i) => i.name === 'create');
    assert.ok(create);
    root.program.instructions.push({
        ...structuredClone(create),
        name: 'createLegacy',
        arguments: [],
        discriminators: [{ kind: 'sizeDiscriminatorNode', size: 0 }],
    });
}

// Never expose opaque batches or structures the decoder cannot interpret.
const excluded = new Set([
    'configureConfidentialTransferAccount',
    'confidentialWithdraw',
    'confidentialTransfer',
    'applyConfidentialPendingBalance',
    'confidentialTransferWithFee',
    'reallocate',
    'withdrawWithheldTokensFromMintForConfidentialTransferFee',
    'withdrawWithheldTokensFromAccountsForConfidentialTransferFee',
    'initializeConfidentialMintBurn',
    'updateConfidentialMintBurnDecryptableSupply',
    'confidentialMint',
    'confidentialBurn',
    'initializeScaledUiAmountMint',
    'updateMultiplierScaledUiMint',
    'initializeTokenMetadata',
    'updateTokenMetadataField',
    'removeTokenMetadataKey',
    'updateTokenMetadataUpdateAuthority',
    'emitTokenMetadata',
    'initializeTokenGroup',
    'updateTokenGroupMaxSize',
    'updateTokenGroupUpdateAuthority',
    'initializeTokenGroupMember',
    'permissionedConfidentialBurn',
    'batch',
]);

function retainReferencedTypes(program) {
    const names = new Set();
    function visit(node) {
        if (!node || typeof node !== 'object') return;
        if (node.kind === 'definedTypeLinkNode' && !names.has(node.name)) {
            names.add(node.name);
            visit(program.definedTypes.find((t) => t.name === node.name));
        }
        Object.values(node).forEach(visit);
    }
    visit(program.instructions);
    visit(program.accounts);
    program.definedTypes = program.definedTypes.filter((t) => names.has(t.name));
}

const num = (name, n) => ({
    kind: 'instructionArgumentNode',
    name,
    defaultValueStrategy: 'omitted',
    docs: [],
    type: { kind: 'numberTypeNode', format: 'u8', endian: 'le' },
    defaultValue: { kind: 'numberValueNode', number: n },
    display: { kind: 'structFieldDisplayNode', skip: 'always' },
});
const fd = (name, offset) => ({ kind: 'fieldDiscriminatorNode', name, offset });

export function deriveToken(r) {
    const program = r.program;
    const get = (name) => {
        const instruction = program.instructions.find((i) => i.name === name);
        assert.ok(instruction, 'Missing instruction ' + program.name + '.' + name);
        return instruction;
    };
    const extended = program.name === 'token2022';
    delete r.additionalPrograms;
    program.instructions = program.instructions.filter((i) => !excluded.has(i.name));
    if (extended) {
        assert.equal(program.instructions.length, 75);
        for (const account of program.accounts) {
            account.data.fields = account.data.fields.filter((f) => f.name !== 'extensions');
        }
        retainReferencedTypes(program);
    }
    const ext = (i, o) => {
        i.display['x-solana-clearsign'] = { ...(i.display['x-solana-clearsign'] ?? {}), ...o };
    };
    get('uiAmountToAmount').display.intent = 'Convert a UI amount to base units';
    const amountBinding = (amount = 'amount') => ({
        amount,
        mint: { source: 'account', name: 'mint' },
        decimals: { source: 'argument', name: 'decimals' },
    });
    const checked = ['transferChecked', 'approveChecked', 'mintToChecked', 'burnChecked'];
    if (extended) checked.push('permissionedBurnChecked', 'confidentialDeposit');
    const checkedLayouts = program.instructions
        .filter((ix) => ix.accounts.some((a) => a.name === 'mint')
            && ['amount', 'decimals'].every((name) => ix.arguments.some((arg) => arg.name === name)))
        .map((ix) => ix.name);
    const expected = extended ? [...checked, 'transferCheckedWithFee'] : checked;
    assert.deepEqual(checkedLayouts.sort(), expected.sort(), 'review checked amount bindings');
    for (const name of checked) ext(get(name), { tokenAmounts: [amountBinding()] });

    // Read the same account as the canonical scale, this time requiring
    // the expected program owner, a valid layout and an initialized mint.
    for (const name of extended ? ['mintTo', 'burn', 'permissionedBurn'] : ['mintTo', 'burn']) {
        ext(get(name), {
            tokenAmounts: [
                {
                    amount: 'amount',
                    mint: { source: 'account', name: 'mint' },
                    decimals: {
                        source: 'mintAccount',
                        accountLink: { kind: 'accountLinkNode', name: 'mint' },
                        path: 'decimals',
                        expect: [{ path: 'isInitialized', value: true }],
                    },
                },
            ],
        });
    }
    const recipient = (a, b) => ({ code: 'recipient_not_authority', unlessSame: [a, b] });
    const close = get('closeAccount');
    close.display.interpolatedIntent =
        'Close ${accounts.account} and send all its SOL to ${accounts.destination}';
    ext(close, { warnings: [recipient('destination', 'owner')] });
    ext(get('withdrawExcessLamports'), { warnings: [recipient('destination', 'authority')] });
    const variant = (base, name, args, discs, display, warnings) => {
        const i = structuredClone(base);
        i.name = name;
        i.arguments = [i.arguments[0], ...args];
        i.discriminators = [fd('discriminator', 0), ...discs];
        i.display = { ...i.display, ...display };
        ext(i, { warnings });
        return i;
    };
    const splice = (name, list) =>
        program.instructions.splice(
            program.instructions.findIndex((i) => i.name === name),
            1,
            ...list,
        );
    const pk = {
        kind: 'instructionArgumentNode',
        name: 'newAuthority',
        docs: [],
        type: { kind: 'publicKeyTypeNode' },
    };
    if (!extended) {
        const sa = get('setAuthority');
        const type = sa.arguments.find((a) => a.name === 'authorityType');
        const authorityWarning = [{ code: 'authority_change' }];
        splice('setAuthority', [
            variant(
                sa,
                'setAccountOwner',
                [num('authorityTypeTag', 2), num('newAuthorityTag', 1), pk],
                [fd('authorityTypeTag', 1), fd('newAuthorityTag', 2)],
                {
                    intent: 'Transfer token account ownership',
                    interpolatedIntent:
                        'Make ${data.newAuthority} the owner of ${accounts.owned} and its tokens',
                },
                authorityWarning,
            ),
            variant(
                sa,
                'setCloseAuthority',
                [num('authorityTypeTag', 3), num('newAuthorityTag', 1), pk],
                [fd('authorityTypeTag', 1), fd('newAuthorityTag', 2)],
                {
                    intent: 'Set close authority',
                    interpolatedIntent:
                        'Allow ${data.newAuthority} to close ${accounts.owned} and take its SOL',
                },
                authorityWarning,
            ),
            variant(
                sa,
                'setMintAuthority',
                [num('authorityTypeTag', 0), num('newAuthorityTag', 1), pk],
                [fd('authorityTypeTag', 1), fd('newAuthorityTag', 2)],
                {
                    intent: 'Set mint authority',
                    interpolatedIntent: 'Allow ${data.newAuthority} to mint new tokens of ${accounts.owned}',
                },
                authorityWarning,
            ),
            variant(
                sa,
                'setFreezeAuthority',
                [num('authorityTypeTag', 1), num('newAuthorityTag', 1), pk],
                [fd('authorityTypeTag', 1), fd('newAuthorityTag', 2)],
                {
                    intent: 'Set freeze authority',
                    interpolatedIntent: 'Allow ${data.newAuthority} to freeze accounts of ${accounts.owned}',
                },
                authorityWarning,
            ),
            variant(
                sa,
                'removeAuthority',
                [type, num('newAuthorityTag', 0)],
                [fd('newAuthorityTag', 2)],
                {
                    intent: 'Remove authority',
                    interpolatedIntent: 'Remove the ${data.authorityType} authority of ${accounts.owned}',
                },
                authorityWarning,
            ),
        ]);
    } else {
        get('setAuthority').display.interpolatedIntent =
            'Change the ${data.authorityType} authority of ${accounts.owned} to ${data.newAuthority}';
        ext(get('setAuthority'), { warnings: [{ code: 'authority_change' }] });
        for (const name of ['transferChecked', 'transferCheckedWithFee']) {
            const ix = get(name);
            // Trailing metas include transfer-hook accounts as well as multisig signers.
            for (const remaining of ix.remainingAccounts ?? []) {
                remaining.display = { kind: 'instructionAccountDisplayNode', label: 'Additional account' };
            }
            ext(ix, { warnings: [{ code: 'possible_transfer_fee' }] });
        }
        get('transferCheckedWithFee').display.interpolatedIntent =
            'Transfer ${data.amount} ${accounts.mint} from ${accounts.source} to ${accounts.destination}, including a fee of ${data.fee}';
        ext(get('transferCheckedWithFee'), { tokenAmounts: [amountBinding(), amountBinding('fee')] });
        for (const [name, code] of Object.entries({
            initializePermanentDelegate: 'permanent_delegate',
            initializeTransferHook: 'transfer_hook',
            updateTransferHook: 'transfer_hook',
            setTransferFee: 'transfer_fee',
            pause: 'token_paused',
            initializeTransferFeeConfig: 'transfer_fee',
            initializeInterestBearingMint: 'interest_bearing',
            updateRateInterestBearingMint: 'interest_bearing',
            disableCpiGuard: 'cpi_guard_disabled',
            initializeMintCloseAuthority: 'authority_change',
            initializeNonTransferableMint: 'non_transferable',
        })) {
            ext(get(name), { warnings: [{ code }] });
        }
    }
    for (const name of ['approve', 'approveChecked'])
        ext(get(name), { warnings: [{ code: 'token_approval' }] });
    const ul = get('unwrapLamports');
    const amt = {
        kind: 'instructionArgumentNode',
        name: 'amount',
        docs: [],
        type: {
            kind: 'numberTypeNode',
            format: 'u64',
            endian: 'le',
            display: {
                kind: 'amountNumberDisplayNode',
                decimals: { kind: 'numberValueNode', number: 9 },
                unit: { kind: 'stringValueNode', string: 'SOL' },
            },
        },
    };
    splice('unwrapLamports', [
        variant(
            ul,
            'unwrapAllLamports',
            [num('amountTag', 0)],
            [fd('amountTag', 1)],
            {
                intent: 'Unwrap all SOL',
                interpolatedIntent:
                    'Unwrap the entire SOL balance of ${accounts.source} to ${accounts.destination}',
            },
            [{ code: 'entire_balance' }, recipient('destination', 'authority')],
        ),
        variant(
            ul,
            'unwrapLamports',
            [num('amountTag', 1), amt],
            [fd('amountTag', 1)],
            {
                interpolatedIntent:
                    'Unwrap ${data.amount} from ${accounts.source} to ${accounts.destination}',
            },
            [recipient('destination', 'authority')],
        ),
    ]);
}

// Separate from the file pin. Updating a source digest must not silently
// overwrite upstream fixes to an instruction that we replace or exclude.
export function verifyTokenDerivation(source, result) {
    const audited = {
        token: '9e338bd82a27a62df1d62bdbedc6c1e6b8406d70389d269a6d6ab9c8b367fdbc',
        token2022: '20f6a7c1f7ba5099dbc36dd212fbaf8c66a7d196e653591ae0e519f4a05ba657',
    };
    const byName = new Map(result.instructions.map((ix) => [ix.name, ix]));
    const changes = source.instructions.filter((ix) => !isDeepStrictEqual(ix, byName.get(ix.name)));
    const input = {
        order: source.instructions.map((ix) => ix.name),
        changes,
        accounts: source.accounts,
        types: source.definedTypes,
    };
    assert.equal(sha256(stringify(input)), audited[source.name],
        source.name + ' instruction order, modified definitions or type layouts changed. Review the overlays.');

    // Only the two split variants rewrite wire layouts. All other retained
    // instructions preserve their upstream arguments, accounts and matching.
    for (const original of changes) {
        if (excluded.has(original.name) || original.name === 'unwrapLamports'
            || (source.name === 'token' && original.name === 'setAuthority')) continue;
        const ix = byName.get(original.name);
        assert.ok(ix, original.name);
        const wire = ({ display, plugins, remainingAccounts, ...rest }) => ({
            ...rest,
            remainingAccounts: remainingAccounts?.map(({ display, ...account }) => account),
        });
        assert.deepEqual(wire(ix), wire(original), original.name);
    }
}
