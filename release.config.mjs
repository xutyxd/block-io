/**
 * semantic-release (.forgejo/workflows/main.yml): the version, from the commits since the last one (Conventional
 * Commits).
 * - Forgejo: the image of the cluster (registry.xuty.dev/block-io), the tag and the release, with the notes.
 * - GitHub: the tag arrives through the mirror and .github/workflows/main.yml publishes that version to Docker Hub
 *   (xutyxd/block-io). Versions are never created there: the mirror deletes from GitHub any tag that Forgejo does
 *   not have.
 *
 * main releases `latest`; develop releases prereleases on the channel `next`.
 */
export default {
    branches: ['main', { name: 'develop', prerelease: 'next', channel: 'next' }],
    plugins: [
        '@semantic-release/commit-analyzer',
        '@semantic-release/release-notes-generator',
        [
            '@semantic-release/exec',
            {
                // The image is pushed before the tag exists: if it fails there is no version anywhere
                prepareCmd:
                    'node scripts/docker-build.mjs ${nextRelease.version} ${nextRelease.channel || "latest"}',
            },
        ],
        './scripts/forgejo-release.mjs',
    ],
};
