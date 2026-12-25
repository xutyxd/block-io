/**
 * semantic-release plugin (step publish): the release of Forgejo, with the notes of the version.
 * Uses the variables and the token of Forgejo Actions.
 */
export async function publish(_config, { env, nextRelease }) {
    const response = await fetch(`${env.GITHUB_API_URL}/repos/${env.GITHUB_REPOSITORY}/releases`, {
        method: 'POST',
        headers: { Authorization: `token ${env.GITHUB_TOKEN}`, 'Content-Type': 'application/json' },
        body: JSON.stringify({
            tag_name: nextRelease.gitTag,
            name: nextRelease.gitTag,
            body: nextRelease.notes,
            prerelease: nextRelease.version.includes('-'),
        }),
    });

    if (!response.ok) {
        throw new Error(`Forgejo release: ${response.status} ${await response.text()}`);
    }

    return { name: 'Forgejo release', url: (await response.json()).html_url };
}
