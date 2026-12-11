# MĒDU Server support: plan

Status: implemented (`src/medu.rs`). Mix (once called Radio), Similar, Like/Not for me and For you
were tested against the real gateway. Vibe search is wired but untested until
AudioMuse is configured on the server (it answers 503 now, so the section stays
hidden). Differences from the plan below: the queue header shows just "Mix"
(the seed title did not fit), and "Play all" on the For you shelf was not added.

## Connection: no new setting

MĒDU Server (`medu-server`) is a Jellyfin-compatible gateway. The user signs
in with the gateway address (e.g. `http://your-server:8097`) in the existing
**Server** field; login, browsing, artwork and streaming pass through unchanged.

- After sign-in and at startup, probe `GET /backend/v1/ready` (2 s timeout).
  200 → server features on; anything else → plain Jellyfin, features hidden.
- Store the result as `Client.medu: Arc<AtomicBool>` (shared by clones) and mirror
  it to a UI global `Prefs.medu-server` so menus can show/hide items.
- Re-probe when going back online; never block the UI on it.
- Settings → account row shows "MĒDU Server" next to the server name when detected.

Already works with zero app changes when pointed at the gateway:
Instant Mix, **Similar Tracks** and **Play Station** (the gateway answers
`/Items/{id}/InstantMix` with its own similarity), and listening history
(it reads the existing `/Sessions/Playing*` reports — no extra event calls needed).

## Code layout

- `src/medu.rs` (new): `impl Client` methods using `http()`/`auth()`:
  `medu_probe`, `similar(id, limit)`, `vibe(query, limit)`, `for_you(limit)`,
  `radio_start(seed) -> session_id`, `radio_next(session, limit) -> (Vec<Track>, exhausted)`,
  `feedback(id, Rating)`. Responses carry Jellyfin DTOs → reuse `Track::from(&Item)`.
  Pass `library_id` from `Client.library` everywhere.
- Unit tests in `medu.rs` against canned JSON (parse `items`, `source`, `exhausted`).
- Keep edits to `app.rs` / `main.rs` / `app.slint` small (they have unrelated WIP).

## Features and where they appear

### 1. Mix (endless "Play Station"; called Radio in this plan's first draft)
- Where: existing **Play Station** item in the track and card menus — no new UI.
- With MĒDU Server: `radio_start(seed)` → play first batch (20). When the queue
  has ≤ 3 tracks left after the current one, fetch `radio_next` and append.
  Stop refilling on `exhausted`, when the user replaces the queue, or on sign-out.
- Queue header shows a small "Radio · <seed title>" label while active.
- Without the server: current Instant Mix behaviour.

### 2. Similar Tracks
- Where: existing **Similar Tracks** page (`Route::Similar`).
- Call `/backend/v1/tracks/{id}/similar` instead of Instant Mix so the seed isn't
  prepended and the `reason` can be shown as the page subtitle
  ("Sounds like …" / "Acoustic match").

### 3. Like / dislike
- Like = the existing heart (Jellyfin favourite) **plus** `feedback(id, like)`;
  un-hearting sends `neutral`. One gesture, no new icon.
- Dislike: new track-menu item **"Not for me"** (shown only with the server):
  sends `dislike`, removes the track from radio/For-you lists, and if it's the
  current radio track skips to next. Toast: "Got it — fewer like this".
- Skips need nothing: the server derives them from playback reports.

### 4. For you (Home)
- Where: Home **Suggestions** shelf (`section.id == "suggestions"`, list `L_RECENT`).
  With the server, fill it from `/backend/v1/recommendations/home?limit=12`
  and title it **"For you"**; without, keep Jellyfin suggestions.
- Shelf-title action "Play all" starts a radio seeded from the first track.
- Refresh on Home reload; the server already avoids repeating recent exposures.

### 5. Vibe search
- Where: Search page. Every query, when the server is present, gets a section
  **"Sounds like “…”"** with up to 12 tracks from `POST /backend/v1/search/vibe`
  (tracks already found by name are not repeated). Desktop puts it above the name
  matches for descriptions (≥ 3 words) or when nothing matches by name, below them
  otherwise; Android always puts it below, so nothing on screen moves when it arrives.
- Run it after the existing search debounce, once per settled query, cancelled
  if the query changes. Hide the section silently on 409/503 (index not ready).
- Optional later: a "Describe a sound" placeholder hint when the field is empty.

## Error handling
- All server calls are best-effort: failure → fall back to the Jellyfin behaviour,
  no error toast except for explicit actions (Not for me, radio start).
- 401 from `/backend` means the Jellyfin token expired — same path as Jellyfin 401.

## Test plan (with real data)
1. Sign in at `http://your-server:8097`; Settings shows MĒDU Server.
2. Similar Tracks on a known song → acoustic/AudioMuse neighbours, not genre mix.
3. Play Station → queue refills past the first 20 tracks; exhausts cleanly.
4. Heart / Not for me → visible on the server dashboard's history; disliked track
   never reappears in radio or For you.
5. For you shelf differs from Jellyfin suggestions and changes after listening.
6. Vibe: "calm instrumental piano" returns piano tracks once the CLAP index is built.
7. Sign in to plain Jellyfin (`:8096`) → every feature hidden, app behaves as today.
