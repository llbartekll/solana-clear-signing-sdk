// Pins upstream sources and derives the wallet-facing token descriptors.
//   node author_core_programs.mjs          write the copies, provenance, manifest and captured scenarios
//   node author_core_programs.mjs --check  regenerate in memory and fail on any drift
//   node author_core_programs.mjs --upstream  compare vendored IDLs to current public sources (read-only)
//
// Source layouts and display metadata are pinned before local overlays. The scenarios
// ending in `-mainnet` or `-devnet` are the instructions of these programs
// found in the transaction captures already committed to the repository; the
// other scenarios in `cases.json` are hand-written and left untouched.

import assert from 'node:assert/strict';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { createFromJson, getValidationItemsVisitor, throwValidatorItemsVisitor } from 'codama';

import { deriveAta, deriveToken, verifyTokenDerivation } from './lib/derive_tokens.mjs';
import { addValueFlow } from './lib/value_flow.mjs';
import {
    completeAccountKeys,
    decodeBase58,
    instructionAccountsWithRoles,
    readJson,
    sha256,
    stringify,
} from './lib/rpc_snapshots.mjs';

const [mode, ...rest] = process.argv.slice(2);
if (rest.length || ![undefined, '--check', '--upstream'].includes(mode)) {
    throw new Error('Usage: node author_core_programs.mjs [--check | --upstream]');
}
const check = mode === '--check';

const oracleDir = dirname(fileURLToPath(import.meta.url));
const repoRoot = join(oracleDir, '..', '..');
const bundleDir = join(repoRoot, 'bindings', 'swift', 'Resources', 'Srf39Core');
const MANIFEST_SOURCE_ID = 'builtin:solana-core';

const PROGRAMS = [
    {
        fixture: 'system',
        file: 'system.json',
        programId: '11111111111111111111111111111111',
        programName: 'system',
        sourceSha256: 'bb1a83194457a7fc735f9e5a806ecaced94a17276fc7b45f356171810f15b63a',
        instructionCount: 14,
        upstream: {
            repository: 'https://github.com/solana-program/system',
            commit: '7cd1035ddad7bd655a4db69f80be8dd9110b812f',
            path: 'idl.json',
        },
    },
    {
        fixture: 'compute-budget',
        file: 'compute-budget.json',
        programId: 'ComputeBudget111111111111111111111111111111',
        programName: 'computeBudget',
        sourceSha256: '1a2e18158513353622cb6e39c075dc06731af76975af33df1468966d24e1ca95',
        instructionCount: 5,
        upstream: {
            repository: 'https://github.com/solana-program/compute-budget',
            commit: '1dff7079c5bc549c8190c9d32c0df48e75a16cb4',
            path: 'idl.json',
        },
    },

    {
        fixture: 'associated-token-account',
        file: 'associated-token-account.json',
        programId: 'ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL',
        programName: 'associatedTokenAccount',
        sourceSha256: 'e47349065e84f1737791464c08c8984bcf97341742487a9dba941acc7a62da67',
        instructionCount: 4,
        version: '1.8.0',
        upstream: {
            repository: 'https://github.com/solana-program/associated-token-account',
            commit: 'efac70a21530802adc55b61259469d8c309b5d09',
            path: 'idl.json',
        },
    },
    {
        fixture: 'token',
        file: 'token.json',
        programId: 'TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA',
        programName: 'token',
        sourceSha256: 'abbbac3d218884396dc7915ed12dea29362cde2f229b738c8308070e9d4813da',
        instructionCount: 28,
        version: '1.0.0',
        upstream: {
            repository: 'https://github.com/solana-program/token',
            commit: 'a33cf713bb4372a7fdfd530deb43d72db6c5b939',
            path: 'idl.json',
        },
    },
    {
        fixture: 'token-2022',
        file: 'token-2022.json',
        programId: 'TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb',
        programName: 'token2022',
        sourceSha256: '8ab5002283f879c79531e6f8b78aceb5a35d5fbfc4d0330d6ead138ba3fc5f43',
        instructionCount: 100,
        version: '1.0.0',
        upstream: {
            repository: 'https://github.com/solana-program/token-2022',
            commit: '2b687f193bfa3c985bdcbf68de410eaae3089a9b',
            path: 'idl.json',
        },
    },
    {
        fixture: 'stake',
        file: 'stake.json',
        programId: 'Stake11111111111111111111111111111111111111',
        programName: 'stake',
        sourceSha256: 'ac2df8529faed628da7b8c4cd7c6d224cd8797ab7f54d446a189e8290276afad',
        instructionCount: 17,
        version: '1.9.2',
        upstream: {
            repository: 'https://github.com/solana-program/stake',
            commit: '5df06a81c8d4021def9f7771edd350aad8d51269',
            path: 'idl.json',
        },
    },
    {
        fixture: 'memo',
        file: 'memo.json',
        programId: 'MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr',
        programName: 'memo',
        sourceSha256: '13e1cd43277ec47113900e964087cc3627b9e83f3ca8eab9c8c5bf02114b571c',
        instructionCount: 1,
        version: '1.0.0',
        upstream: {
            repository: 'https://github.com/solana-program/memo',
            commit: 'f6519e42edd155e48f40d8b6a5f735d41f4c747f',
            path: 'idl.json',
        },
    },
];

// Deliberately separate from offline CI. Do not fetch, write or trust new
// descriptors as part of the ordinary derivation.
if (mode === '--upstream') {
    for (const { fixture, upstream, sourceSha256 } of PROGRAMS) {
        const repo = upstream.repository.slice('https://github.com/'.length);
        const url = `https://raw.githubusercontent.com/${repo}/HEAD/${upstream.path}`;
        const response = await fetch(url, { signal: AbortSignal.timeout(20000) });
        if (!response.ok) throw new Error(`${fixture} upstream HTTP ${response.status}`);
        const hash = sha256(Buffer.from(await response.arrayBuffer()));
        const status = hash === sourceSha256 ? 'unchanged' : `changed (sha256 ${hash})`;
        console.log(`${fixture} vs ${upstream.commit}  ${status}`);
    }
    process.exit(0);
}

/** Committed `getTransaction` results, in a stable order. */
const CAPTURES = [
    { cluster: 'mainnet', directory: join(repoRoot, 'conformance', 'captures', 'mainnet', 'Transactions') },
    {
        cluster: 'devnet',
        directory: join(repoRoot, 'ios-demo', 'Resources', 'DevnetExamples', 'Transactions'),
    },
].flatMap(({ cluster, directory }) =>
    readdirSync(directory)
        .filter((name) => name.endsWith('.json'))
        .sort()
        .map((name) => ({
            cluster,
            id: name.slice(0, -'.json'.length),
            path: join(directory, name),
            repoPath: join(directory, name).slice(repoRoot.length + 1),
        })),
);

const outputs = [];
const manifest = { schemaVersion: 1, sourceId: MANIFEST_SOURCE_ID, idls: [] };

for (const program of PROGRAMS) {
    const vendoredPath = join(repoRoot, 'vendor', 'idl', program.file);
    const bytes = readFileSync(vendoredPath);
    assert.equal(
        sha256(bytes),
        program.sourceSha256,
        `vendor/idl/${program.file} changed; re-pin the source`,
    );
    const source = JSON.parse(bytes.toString('utf8'));
    assert.equal(source.program.instructions.length, program.instructionCount);
    const derived = program.fixture !== 'compute-budget';
    if (program.fixture === 'associated-token-account') deriveAta(source);
    if (['token', 'token-2022'].includes(program.fixture)) deriveToken(source);
    if (program.fixture === 'stake') {
        // Keep only types used by instructions. On-chain stake state has tuple variants.
        source.program.accounts = [];
        source.program.definedTypes = source.program.definedTypes.filter(t =>
            ['authorized', 'lockup', 'stakeAuthorize', 'epoch', 'unixTimestamp'].includes(t.name));
        for (const ix of source.program.instructions) {
            if (ix.name.startsWith('authorize') || ix.name.startsWith('setLockup')) {
                ix.display['x-solana-clearsign'] = { warnings: [{ code: 'authority_change' }] };
            }
        }
    }
    if (program.fixture === 'memo') {
        // Same raw UTF-8 layout on SPL Memo v2. Keep untrusted text out of sentences.
        source.program.publicKey = program.programId;
        delete source.program.instructions[0].display.interpolatedIntent;
        source.program.instructions[0].remainingAccounts[0].display.label = 'Account';
    }
    addValueFlow(source.program);
    if (['token', 'token-2022'].includes(program.fixture)) {
        verifyTokenDerivation(JSON.parse(bytes.toString('utf8')).program, source.program);
    }
    const indent = program.fixture === 'system' ? 4 : 2;
    const json = derived ? JSON.stringify(source, null, indent) + '\n' : bytes.toString('utf8');
    const rootDigest = sha256(Buffer.from(json));
    const codama = createFromJson(json);
    const root = codama.getRoot();
    assert.equal(root.standard, 'codama');
    assert.equal(root.version, program.version ?? '1.0.0', `${program.fixture}: RootNode version`);
    assert.equal(root.program.publicKey, program.programId);
    assert.equal(root.program.name, program.programName);
    const descriptorCount = { 'associated-token-account': 5, token: 32, 'token-2022': 76 };
    assert.equal(
        root.program.instructions.length,
        descriptorCount[program.fixture] ?? program.instructionCount,
    );
    assert.equal((root.additionalPrograms ?? []).length, 0);
    for (const instruction of root.program.instructions) {
        assert.ok(
            instruction.display?.intent,
            `${program.fixture}.${instruction.name} has no upstream intent`,
        );
    }
    codama.accept(throwValidatorItemsVisitor(getValidationItemsVisitor(), 'error'));

    const fixtureDir = join(repoRoot, 'conformance', 'fixtures', program.fixture);
    const casesPath = join(fixtureDir, 'cases.json');
    const cases = readJson(casesPath);
    const captured = capturedScenarios(program);
    const handWritten = cases.scenarios.filter((scenario) => !isCaptured(scenario.name));
    const merged = { ...cases, scenarios: [...handWritten, ...captured.map((entry) => entry.scenario)] };

    const provenance = {
        idl: {
            ...program.upstream,
            vendoredCopy: `vendor/idl/${program.file}`,
            sourceSha256: program.sourceSha256,
            programVersion: root.program.version,
        },
        capturedScenarios: captured.map(({ scenario, source }) => ({ name: scenario.name, ...source })),
        notes: [
            derived
                ? 'Derived by author_core_programs.mjs with SDK displays and sRFC 41 value-flow metadata. The source and derived hashes are recorded separately.'
                : 'root.json is byte-identical to the pinned upstream IDL.',
            program.fixture === 'token-2022'
                ? 'Cases with signatures come from mainnet. Explicit fee examples use local synthetic messages. Other scenarios are synthetic.'
                : 'The listed scenarios use captured message bytes and account roles. All other scenarios are synthetic.',
        ],
        rootSha256: rootDigest,
    };

    outputs.push(
        [join(fixtureDir, 'root.json'), json],
        [join(bundleDir, program.file), json],
        [join(fixtureDir, 'provenance.json'), stringify(provenance)],
        [casesPath, `${JSON.stringify(merged, null, 2)}\n`],
    );
    manifest.idls.push({
        programId: program.programId,
        file: program.file,
        sha256: rootDigest,
        version: root.program.version,
        reference: `${program.upstream.repository}/blob/${program.upstream.commit}/${program.upstream.path}`,
    });
}
outputs.push([join(bundleDir, 'srf39-manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`]);

if (check) {
    for (const [path, expected] of outputs) {
        let actual;
        try {
            actual = readFileSync(path, 'utf8');
        } catch (error) {
            throw new Error(`Missing ${path}: run author:core (${error.message})`);
        }
        assert.equal(
            actual,
            expected,
            `${path} is not reproducible from vendor/idl and the committed captures`,
        );
    }
    process.stdout.write(
        `verified core program IDLs (${PROGRAMS.map((program) => program.fixture).join(', ')})\n`,
    );
} else {
    for (const [path, content] of outputs) {
        writeFileSync(path, content);
    }
    process.stdout.write(
        `wrote core program IDLs (${PROGRAMS.map((program) => program.fixture).join(', ')})\n`,
    );
}

function isCaptured(name) {
    return name.endsWith('-mainnet') || name.endsWith('-devnet') || name.endsWith('-example');
}

/** Every top-level instruction of `program` in the committed captures. */
function capturedScenarios(program) {
    const scenarios = [];
    const captures = [...CAPTURES];
    if (['stake', 'memo'].includes(program.fixture)) {
        const repoPath = 'conformance/captures/mainnet-replays.json';
        readJson(join(repoRoot, repoPath)).forEach((result, i) => {
            captures.push({ result, repoPath, id: `replay-${i}`, cluster: 'mainnet' });
        });
    }
    for (const capture of captures) {
        const result = capture.result ?? readJson(capture.path);
        const keys = completeAccountKeys(result);
        result.transaction.message.instructions.forEach((instruction, index) => {
            if (keys[instruction.programIdIndex] !== program.programId) return;
            const accounts = instructionAccountsWithRoles(result, index);
            // The pinned IDL describes modern Stake. Project the legacy sysvars
            // out for Codama only. iOS replays the original messages directly.
            if (program.fixture === 'stake') {
                const opcode = Buffer.from(decodeBase58(instruction.data)).readUInt32LE();
                const layout = { 2: [2, 3], 4: [2, 2], 5: [1, 1] }[opcode];
                if (layout && accounts[layout[0]]?.address === 'SysvarC1ock11111111111111111111111111111111') {
                    accounts.splice(...layout);
                }
            }
            scenarios.push({
                scenario: {
                    name: `${capture.id}-ix${index}-${capture.cluster}`,
                    dataBase64: Buffer.from(decodeBase58(instruction.data)).toString('base64'),
                    accounts,
                },
                source: {
                    capture: capture.repoPath,
                    signature: result.transaction.signatures[0],
                    slot: result.slot,
                    instructionIndex: index,
                },
            });
        });
    }
    if (program.fixture === 'token-2022') {
        const capture = 'conformance/captures/token-2022/token-2022-snapshots.json';
        const snapshot = readJson(join(repoRoot, capture));
        assert.equal(snapshot.programAddress, program.programId);
        for (const { scenario, source } of snapshot.cases) {
            scenarios.push({ scenario, source: { capture, ...source } });
        }
    }
    assert.ok(scenarios.length > 0, `no committed capture contains a ${program.fixture} instruction`);
    return scenarios;
}
