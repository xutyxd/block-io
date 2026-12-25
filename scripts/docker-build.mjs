/**
 * Builds the image for amd64 and arm64, and pushes it to Docker Hub (xutyxd/block-io) or to DOCKER_REPOSITORY.
 *   node scripts/docker-build.mjs 1.2.0 latest
 *   PUSH=false node scripts/docker-build.mjs 1.2.0       only builds it, for this machine (docker images)
 *
 * Tags: the version and, if there is one, the channel: `latest` (releases of main) or `next` (releases of develop).
 * BUILDX is the command of buildx, for machines without the docker CLI.
 */
import { execFileSync } from 'node:child_process';

const REPOSITORY = process.env.DOCKER_REPOSITORY ?? 'xutyxd';
const [BUILDX, ...BUILDX_ARGS] = (process.env.BUILDX ?? 'docker buildx').split(' ');
const PLATFORMS = process.env.DOCKER_PLATFORMS ?? 'linux/amd64,linux/arm64';

const [version, channel] = process.argv.slice(2);

if (!version) {
    console.error('Usage: node scripts/docker-build.mjs <version> [channel]');
    process.exit(1);
}

// Commit of the build
const revision = execFileSync('git', ['rev-parse', 'HEAD'], { encoding: 'utf8' }).trim();
const push = process.env.PUSH !== 'false';
const tags = [version, channel].filter(Boolean).map((tag) => `${REPOSITORY}/block-io:${tag}`);

const args = [
    ...BUILDX_ARGS,
    'build',
    '--build-arg',
    `VERSION=${version}`,
    '--build-arg',
    `REVISION=${revision}`,
    ...tags.flatMap((tag) => ['--tag', tag]),
    // Several platforms can only be pushed: a local build is for this machine
    ...(push ? ['--platform', PLATFORMS, '--push'] : ['--load']),
    '.',
];

console.log(`${BUILDX} ${args.join(' ')}`);
execFileSync(BUILDX, args, { stdio: 'inherit' });
