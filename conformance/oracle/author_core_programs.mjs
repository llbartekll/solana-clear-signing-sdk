// Pins the upstream System and Compute Budget IDLs. Nothing is derived: the
// fixture RootNodes and the copies bundled with the Swift package are the
// vendored upstream bytes, so every digest equals the upstream file's.
//
//   node author_core_programs.mjs          write the copies, provenance, manifest and captured scenarios
//   node author_core_programs.mjs --check  regenerate in memory and fail on any drift
//
// Display metadata (intents, labels, SOL amounts) is upstream's. The scenarios
// ending in `-mainnet` or `-devnet` are the instructions of these programs
// found in the transaction captures already committed to the repository; the
// other scenarios in `cases.json` are hand-written and left untouched.

import assert from 'node:assert/strict';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { createFromJson, getValidationItemsVisitor, throwValidatorItemsVisitor } from 'codama';

import {
    completeAccountKeys,
    decodeBase58,
    instructionAccountsWithRoles,
    readJson,
    sha256,
    stringify,
} from './lib/rpc_snapshots.mjs';

const CHECK_FLAG = '--check';
const args = process.argv.slice(2);
if (args.some(arg => arg !== CHECK_FLAG)) {
    throw new Error(`Usage: node author_core_programs.mjs [${CHECK_FLAG}]`);
}
const check = args.includes(CHECK_FLAG);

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
];

/** Committed `getTransaction` results, in a stable order. */
const CAPTURES = [
    { cluster: 'mainnet', directory: join(repoRoot, 'conformance', 'captures', 'mainnet', 'Transactions') },
    { cluster: 'devnet', directory: join(repoRoot, 'ios-demo', 'Resources', 'DevnetExamples', 'Transactions') },
].flatMap(({ cluster, directory }) =>
    readdirSync(directory)
        .filter(name => name.endsWith('.json'))
        .sort()
        .map(name => ({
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
    assert.equal(sha256(bytes), program.sourceSha256, `vendor/idl/${program.file} changed; re-pin the source`);
    const json = bytes.toString('utf8');
    const codama = createFromJson(json);
    const root = codama.getRoot();
    assert.equal(root.standard, 'codama');
    assert.equal(root.version, '1.0.0', `${program.fixture}: RootNode version`);
    assert.equal(root.program.publicKey, program.programId);
    assert.equal(root.program.name, program.programName);
    assert.equal(root.program.instructions.length, program.instructionCount);
    assert.equal((root.additionalPrograms ?? []).length, 0);
    for (const instruction of root.program.instructions) {
        assert.ok(instruction.display?.intent, `${program.fixture}.${instruction.name} has no upstream intent`);
    }
    codama.accept(throwValidatorItemsVisitor(getValidationItemsVisitor(), 'error'));

    const fixtureDir = join(repoRoot, 'conformance', 'fixtures', program.fixture);
    const casesPath = join(fixtureDir, 'cases.json');
    const cases = readJson(casesPath);
    const captured = capturedScenarios(program);
    const handWritten = cases.scenarios.filter(scenario => !isCaptured(scenario.name));
    const merged = { ...cases, scenarios: [...handWritten, ...captured.map(entry => entry.scenario)] };

    const provenance = {
        idl: {
            ...program.upstream,
            vendoredCopy: `vendor/idl/${program.file}`,
            sourceSha256: program.sourceSha256,
            programVersion: root.program.version,
        },
        capturedScenarios: captured.map(({ scenario, source }) => ({ name: scenario.name, ...source })),
        notes: [
            'root.json is the upstream IDL byte for byte: wire layouts and display metadata are upstream’s, with no local additions.',
            'The scenarios listed here reuse instruction bytes and account metas from transaction captures committed for other fixtures; the remaining scenarios are synthetic.',
        ],
        rootSha256: program.sourceSha256,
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
        sha256: program.sourceSha256,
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
        assert.equal(actual, expected, `${path} is not reproducible from vendor/idl and the committed captures`);
    }
    process.stdout.write(`verified core program IDLs (${PROGRAMS.map(program => program.fixture).join(', ')})\n`);
} else {
    for (const [path, content] of outputs) {
        writeFileSync(path, content);
    }
    process.stdout.write(`wrote core program IDLs (${PROGRAMS.map(program => program.fixture).join(', ')})\n`);
}

function isCaptured(name) {
    return name.endsWith('-mainnet') || name.endsWith('-devnet');
}

/** Every top-level instruction of `program` in the committed captures. */
function capturedScenarios(program) {
    const scenarios = [];
    for (const capture of CAPTURES) {
        const result = readJson(capture.path);
        const keys = completeAccountKeys(result);
        result.transaction.message.instructions.forEach((instruction, index) => {
            if (keys[instruction.programIdIndex] !== program.programId) return;
            scenarios.push({
                scenario: {
                    name: `${capture.id}-ix${index}-${capture.cluster}`,
                    dataBase64: Buffer.from(decodeBase58(instruction.data)).toString('base64'),
                    accounts: instructionAccountsWithRoles(result, index),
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
    assert.ok(scenarios.length > 0, `no committed capture contains a ${program.fixture} instruction`);
    return scenarios;
}
