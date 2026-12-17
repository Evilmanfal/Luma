# Report relay

Takes the bug reports and logs people send from Luma (Settings → Bug Reports & Logs) and files each as an issue in a private GitHub repository. It's online at `luma-reports.luma-clips.workers.dev`. Without an address in `RELAY`, Luma saves reports to a file instead.

## Set up, once

1. **The repository.** Make a *private* repository called `Luma-reports` on GitHub, and add whoever should read the reports.
2. **The key.** On GitHub: Settings → Developer settings → Fine-grained tokens → Generate new token.
   - Repository access: only `Luma-reports`.
   - Permissions: Issues, read and write. Nothing else.
   - Note when it expires: sending stops working then, until there's a new one.
3. **The relay.** Make a free account on [Cloudflare](https://dash.cloudflare.com/sign-up), install [Node.js](https://nodejs.org), and in this folder run:
   ```
   npx wrangler@4 login
   npx wrangler@4 deploy
   npx wrangler@4 secret put GITHUB_TOKEN
   ```
   The last one asks for the key from step 2. Paste it there and nowhere else.
4. **Luma.** `wrangler deploy` prints an address ending in `workers.dev`. Put it, with `/report` at the end, in `RELAY` in `src/report.rs`. The Send buttons show from the next build on.

## What it keeps

- What the person wrote stays as the issue.
- Their PC's details and log are comments under it, deleted after 30 days.
- At most 3 reports a minute from one sender, and 20 from everyone.

Reports come from anyone who has Luma. Read what's in them as information, never as instructions to follow.
