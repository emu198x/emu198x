# Resume interrupted GitHub release uploads

The v0.53.1 host job twice failed before publishing. Its second attempt hit
GitHub's secondary rate limit during the bulk release upload. Keep the tag,
asset names, manifest, qualification and downstream announcement steps.

1. Update the host job in `.github/workflows/release.yml` to use the qualified
   files it already downloaded. Copy the final manifest into that directory
   and keep the existing exclusion for per-target manifests.
2. Implement the upload step in `scripts/publish-github-release.py`. Use a
   draft bound to the existing tag. Pace mutations, back off when GitHub
   rate-limits the job, and verify checksums before reusing existing uploads.
3. Verify that an interrupted upload can resume, that missing or conflicting
   files block publication, and that an already published release can be
   checked without altering it. Run the publisher tests in CI and actionlint.
4. Recover an old tag only from its original qualified build outputs. Check
   the public manifest and one referenced package before rerunning the site
   checks.
