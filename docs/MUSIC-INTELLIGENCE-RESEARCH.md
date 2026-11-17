# Music intelligence for Cadenza

Research into a server-side companion that reads the same music files as Jellyfin and powers similar tracks, smart radio, personal mixes and vibe search.

**Researched:** 17 November 2026. **Status:** research and proposed design; no backend implemented. Web research used Navigator search and fetch, prioritizing project documentation, source code, model cards and papers. Numbered references are at the end.

## 1. Main recommendation

Build around **audio similarity + listening behavior + playlist selection rules**. Add a separate audio/text model for natural-language vibes. Direct access to the files makes this possible without depending on a commercial music catalogue.

Before writing the analysis engine, benchmark **AudioMuse-AI** and **Harmonie** against a small part of the real library. Both already connect sonic analysis to Jellyfin. AudioMuse-AI is the broadest feature match; Harmonie is particularly close to the proposed direct-file companion architecture. [1–5]

For a custom service, the recommended starting design is:

- Python API and background analysis workers, separately runnable from the desktop app.
- Read-only access to music directories; Jellyfin API for catalogue IDs, permissions, favorites and playlist integration.
- One practical music embedding model, initially MusiCNN or Discogs-EffNet as a baseline.
- CLAP/DCLAP for text-to-music search, benchmarked separately from track similarity.
- PostgreSQL with pgvector for metadata, events, durable jobs and vectors in one system.
- Multiple taste profiles per user, a short-term session profile, and reranking for diversity and freshness.
- Model adapters so MuQ, MuQ-MuLan, MERT or another encoder can be evaluated later without redesigning the service.

These are engineering recommendations, not measured winners for this library. The strongest system will come from local listening tests and useful feedback, rather than picking the largest model.

### What this would unlock

| Feature | Example | Main ingredients |
| --- | --- | --- |
| Similar tracks | “More that actually sounds like this” | Music embeddings, deduplication, diversity |
| Seed radio | Keep playing around one song or several artists | Similarity, seed anchoring, session feedback |
| Vibe search | “Warm, mellow instrumental music for a rainy evening” | Paired text/audio encoder, descriptors, filters |
| Smart suggestions | “Things I might enjoy right now” | Taste profiles, recent session, novelty |
| Daily mixes | Separate mixes for different parts of my taste | Clustering listening history, similar candidates |
| Rediscovery | Songs I used to love but have forgotten | Historical plays, recency, content similarity |
| Discovery within my library | Unplayed tracks close to my interests | New-item embeddings, exploration budget |
| Sonic journey | Go from track A to track B gradually | Neighbor graph and transition-aware path search |
| Energy arc | Start relaxed, build up, finish softly | Descriptors and sequence optimization |
| Similar albums/artists | Find another album with this sound | Several representative vectors per entity |

## 2. What Cadenza does today

The current repository is a Rust/Slint desktop Jellyfin client. The useful integration points are already there:

- `src/jellyfin.rs`: `instant_mix()` requests `/Items/{id}/InstantMix`.
- `src/app.rs`: `load_similar()` uses that mix for Similar Tracks.
- `src/main.rs`: station playback also uses Instant Mix.
- `src/jellyfin.rs`: `suggestions()` uses `/Items/Suggestions` and fills gaps with random tracks. With a selected library it skips the suggestions endpoint and uses the random fallback.
- The app already reports playback to Jellyfin and can create playlists.

Jellyfin's upstream `MusicManager.cs`, inspected during research, builds Instant Mix from genre IDs, randomly ordered, with a 200-item internal limit. Song mixes prepend the seed. This is a metadata-based fallback, not acoustic nearest-neighbor search. That observation applies to the inspected upstream source; installed versions and plugins can change it. [6]

The companion should return **Jellyfin item IDs**. Cadenza can keep using Jellyfin for playback, artwork and normal library operations. The recommendation service does not need to become another streaming server.

## 3. Four different meanings of “matching files”

It helps to keep these separate from the start:

1. **Same file:** a byte hash detects an exact duplicate. Retagging changes the hash even if the audio is unchanged.
2. **Same recording:** an acoustic fingerprint can help associate different encodes of the same performance. Chromaprint/AcoustID belongs here. Fingerprint matching needs tolerances and verification; it is not simply byte equality. [7]
3. **Similar sound:** a learned embedding or acoustic feature vector helps find related timbre, rhythm, instrumentation or style.
4. **Good recommendation:** something this user will enjoy in this context. It may deliberately sound different from the current track.

Use hashes and fingerprints for identity and duplicate suppression. Use music embeddings for similarity. Use behavior and session context for recommendations. A fingerprint database on its own will not produce good vibe radio.

“Same recording,” “same composition,” “cover version,” “live performance” and “remaster” also need separate relationships. A user might want to hide alternate masters in radio but still browse them in an album view.

## 4. What other systems are doing

### 4.1 AudioMuse-AI: the strongest feature-overlap reference

AudioMuse-AI documents local sonic analysis, similar-song playlists, clustering, music maps, paths between songs, listening-based discovery, ADD/SUBTRACT seeds, text search, lyrics search and recording search. Its Jellyfin plugin exposes feature endpoints and integrates with Instant Mix. [1, 2]

The current architecture documents:

- Flask API/web process plus separate workers.
- PostgreSQL as the data store and job queue, using `FOR UPDATE SKIP LOCKED` and notifications.
- ONNX inference for MusiCNN and DCLAP, with additional models for lyrics-related processing.
- Separate indexes for different representations; its current implementation documents disk-paged IVF indexes.
- Analysis results mapped back to media-server catalogue items.
- Incremental processing and index reloads while work continues. [3, 4]

**What to borrow:** multiple representations, queue/API separation, media-server adapters, incremental jobs, grounded natural-language queries, and client capability discovery.

**What to evaluate before adopting:** actual ranking quality, operating memory, API stability, multi-user authorization, version compatibility, and how its audio acquisition works with direct mounts. The documented core flow downloads audio from media servers; the project also lists a Local Bridge. Do not assume the core deployment automatically uses Jellyfin's filesystem paths. [1, 3]

Its “Sonic Fingerprint” feature is a listening-profile feature name; do not confuse it with an identity fingerprint such as Chromaprint.

### 4.2 Harmonie: especially relevant to direct file access

The Harmonie service scans local directories, reads tags with Mutagen, analyzes audio with Essentia, stores results in SQLite and exposes an HTTP API. It produces embeddings, musical descriptors and probabilities for 400 Discogs styles. The documented Docker example mounts music read-only. [5]

Its Jellyfin plugin provides:

- Audio-based Instant Mix and seeded radio.
- Drift mixes that expand outward from successive seeds.
- Per-user personal mixes and On Repeat playlists.
- Genre/style playlists exposed as ordinary Jellyfin playlists.
- Its own listening database, including listened duration, pauses/seeks, completion, early skips and client identity. It imports historical Jellyfin play totals, but cannot recover detailed past activity. [8]

**What to borrow:** the clean direct-file service boundary, all-client playlist compatibility and explicit event capture. This is an unusually close reference implementation for the requested architecture.

**What it does not establish:** superiority over AudioMuse-AI or a text/audio model. Its documentation describes a narrower product and a specific runtime/platform support matrix. Treat future features listed as “Upcoming” as future features.

### 4.3 Plex/Plexamp: a product-quality target

Plex documents local neural sonic analysis used for similar tracks/albums/artists, Track Radio, Album Radio and Mixes For You. The latter clusters recently played albums and adds sonically similar albums, with historical mixes as well. Analysis runs as scheduled or new-media work, and stores results separately from the music files. [9]

**Lesson:** sonic analysis is a reusable catalogue layer. Several polished discovery surfaces can be built on it. The public documentation does not disclose enough to reproduce Plex's exact models or ranking recipe, so claims that another open model is “the Plex algorithm” would be speculation.

### 4.4 LMS: practical CPU-first similarity

Lightweight Music Server documents MusiCNN-based similarity, related artists/albums and endless radio, with tag-based recommendations as an alternative. Its README reports roughly 1,000 tracks/hour on a Raspberry Pi 4 to 25,000/hour on an i5-13500, depending on threads and storage. Those are project-reported examples, not Cadenza benchmarks. [10]

**Lesson:** useful acoustic recommendations do not require a GPU or a massive generative model.

### 4.5 bliss-rs: a Rust-friendly baseline

bliss-rs analyzes songs and generates playlists from distances between acoustic features. It supports custom distance metrics, metric learning, persistent library analysis and either FFmpeg or Symphonia decoding. [11]

**Good fit:** a lower-complexity Rust service or baseline for transition/similarity experiments.

**Tradeoff:** handcrafted acoustic distances do not provide open-ended text-to-music retrieval. Sharing a language with Cadenza is useful, but should not outweigh recommendation quality or model availability.

### 4.6 ListenBrainz/Troi: behavior and external discovery

ListenBrainz exposes collaborative-filtering recording recommendations. Troi combines recommendation sources in pipelines and resolves globally identified recordings against a local collection using MusicBrainz IDs and metadata matching. It supports radio and periodic recommendation playlists. [12, 13]

**Lesson:** external discovery and local availability are separate stages. Optional ListenBrainz enrichment can supply a population-level signal that a household server cannot learn by itself.

Keep it optional: external recommendations can refer to tracks absent from the library, and ID coverage will be uneven. A useful local-only system must still work without it.

### 4.7 Spotify research: useful principles, different scale

Spotify's 2025 publication describes user representations combining audio and playlist-co-occurrence signals across multiple time scales, with near-real-time updates and version-aligned embedding batches. Downstream retrieval and ranking use these representations. This is one published production framework, not a complete description of every Spotify recommender. [14]

**Borrow:** separate enduring taste from fresh intent, combine sound with behavior, and keep embedding versions aligned.

**For Cadenza:** several lightweight taste centroids plus an event stream are a sensible first approximation. Training Spotify-scale models on a few household users is not.

### Comparison at a glance

| Option | Main attraction | Main limitation for this project | Best role |
| --- | --- | --- | --- |
| AudioMuse-AI + plugin | Broad discovery toolbox, existing Jellyfin integration | More moving parts; verify file-access and permission behavior | First end-to-end benchmark / potential reuse |
| Harmonie + plugin | Direct-file analysis, native Jellyfin playlists, listening capture | Narrower features; Essentia/model dependencies | Closest deployment reference / potential reuse |
| Custom Python companion | Full control over models, ranking and Cadenza API | We own scanning, identity, jobs and evaluation | Long-term option if reuse misses real needs |
| Custom Rust + bliss/ONNX | Rust operations and acoustic baseline | More model/preprocessing integration work | Alternative when deployment simplicity wins |
| ListenBrainz/Troi | Collaborative and cross-catalogue discovery | External dependency and local matching coverage | Optional additional candidate source |

## 5. Which analysis approaches deserve a benchmark?

### 5.1 Traditional descriptors

Extract tempo, beat confidence, key/mode confidence, loudness, dynamics, spectral/timbral summaries and, if available, vocal/instrumental or mood scores.

These are useful for controls and explanations: “slower,” “less vocal,” “steady energy,” or “avoid abrupt transitions.” They are weaker as the entire recommender because similar BPM and key do not imply similar music.

Important details:

- Tempo has half/double-time ambiguity. Compare plausible beat rates, not only raw BPM difference.
- Key is not a linear number; use tonal relationships, and weaken its influence when confidence is low.
- RMS/loudness is not perceived emotional energy. A loud master is not automatically a high-energy song.
- Danceability, valence and mood estimates are model outputs, not objective properties or universal truths.
- Standardize numeric features using a versioned scaler. Otherwise one feature's units can dominate distance.

### 5.2 Music-specific neural embeddings

An embedding turns an audio segment into a numeric representation. Nearby representations can retrieve related music. Several candidates deserve comparison:

| Model family | Why consider it | Important constraint | Suggested priority |
| --- | --- | --- | --- |
| MusiCNN | Established in AudioMuse-AI/LMS; compact music-tagging baseline | Tag-trained representation may miss fine musical relationships | First baseline |
| Discogs-EffNet | Music style embeddings; contrastive artist/album/track variants | Select the objective that matches the task; model licensing | First challenger |
| MAEST | Richer music representations and style-classification options | More compute; layer/pooling choices matter | Later challenger |
| MERT | Self-supervised acoustic music understanding; 95M/330M variants | No native text tower; representation layer matters | Quality experiment |
| MuQ | Modern self-supervised music encoder | ~300M parameters; exact preprocessing and pooling required | Quality experiment |
| MuQ-MuLan | Music/text retrieval in a joint space | ~700M parameters; non-commercial weights | Premium quality experiment |
| CLMR, MusicFM, MULE, others | Broader research comparison space | More implementation/evaluation work | Revisit if shortlist underperforms |

Essentia documents MusiCNN, Discogs-EffNet and MAEST, including different training objectives and task heads. MERT's model card explicitly notes that different layers suit different tasks. MuQ's official repository describes both MuQ and MuQ-MuLan, requiring 24 kHz audio, and recommends fp32 MuQ inference to avoid potential NaNs. [15–17]

Do not treat a larger parameter count or a tagging leaderboard as proof of better recommendations. A 2026 study compares nine pretrained audio representations across five recommendation approaches and finds significant differences between MIR-task performance and recommendation performance. Its results use Music4All-Onion and particular evaluation setups, not this Jellyfin library. [18]

### 5.3 CLAP and DCLAP for natural-language vibes

CLAP learns paired audio/text representations. That enables a text query to retrieve audio without needing the query words in the file tags. LAION provides music-oriented checkpoints as well as general-audio variants; use a music checkpoint as a deliberate choice, rather than silently loading the default. [19]

DCLAP distills CLAP's audio branch while retaining a paired text tower and 512-dimensional space. Its README reports a roughly 7M-parameter audio branch and 5–6× faster execution on its Raspberry Pi 5 test. Treat that as a project claim to reproduce. Its documented recipe uses 48 kHz audio, overlapping 10-second segments and pooling followed by normalization. [20]

**Recommendation:** benchmark DCLAP versus full music-CLAP for CPU cost and vibe-search relevance; optionally add MuQ-MuLan as the heavier challenger.

Text-to-audio similarity is not a calibrated probability. A score of `0.65` does not mean “65% happy.” Prompt wording changes results, negation/counting can be unreliable, and “rainy evening” is an association rather than a measurable acoustic attribute.

Use structured filters when accuracy matters: a BPM range, a library boundary, a language tag, or an explicit ban should not depend entirely on a poetic prompt.

### 5.4 Lyrics and LLMs

Audio and lyric meaning are complementary. “Sad sounding” and “lyrics about heartbreak” are different searches. If wanted later, embed existing lyrics separately and combine their retrieval results with audio results. Automatic transcription of singing is expensive and can be inaccurate; start with embedded or sidecar lyrics.

An LLM can turn a request into validated query parameters, explain evidence, or name a playlist. The retrieval engine should select actual catalogue IDs. Do not ask a text-only LLM to infer how an unfamiliar local file sounds or invent a playlist from titles alone.

AudioMuse-AI's documented chat pipeline uses tool calls grounded in actual library queries, a useful pattern to borrow. [4]

### 5.5 Behavior models

Audio works on a newly added track before anyone has listened. Behavior reveals preferences that sound alone cannot explain.

Start with favorites, completion, repeat listening, manual queue additions, playlist additions and session context. With enough real interactions, compare item-to-item co-occurrence, implicit ALS/BPR or a hybrid model. The `implicit` library provides these baselines. [21]

A single-user server is a poor training set for population-level collaborative filtering. It can still support personal content profiles and session adaptation. A family server may benefit from shared signals, but each user's favorites, history and recommendations must remain distinct.

## 6. Proposed direct-file analysis pipeline

```text
Jellyfin catalogue/API -----> ID + permissions + metadata mapping
                                     |
Shared music files (read-only) -> scanner -> durable jobs
                                             |
                                   decode / validate / segment
                                             |
                          music embeddings + descriptors + text/audio embeddings
                                             |
                          versioned features + searchable vector indexes
                                             |
Cadenza feedback -> event history -> profiles -> candidate retrieval
                                             |
                               filtering -> ranking -> diversity -> sequencing
                                             |
                          Jellyfin IDs + explanations -> Cadenza queue
```

### Catalogue mapping

Use an internal asset ID, a Jellyfin server identity and a Jellyfin item ID. Never use a title or an absolute path as the only identity.

Map Jellyfin paths to the worker's mounts explicitly, for example `/srv/music` on Jellyfin to `/music` in the worker. Use normalized path components and configured roots; a naive string prefix replacement can confuse `/music` and `/music-old`. Resolve symlinks consistently.

If paths are unavailable to the integration account, use an administrator-managed mapping/indexing stage. Do not assume every user token can read server-side paths. The worker can analyze shared files globally, but serving results still requires user-specific Jellyfin visibility checks.

Direct filesystem access means the analysis reader can see more than a particular Jellyfin user. File access is therefore not the recommendation authorization boundary.

### Incremental scanning and identity

1. List catalogue items and permitted scan roots; reconcile files with Jellyfin mappings.
2. Use size and modification time for a cheap change check, with content validation when needed.
3. Record a file hash and optionally a recording fingerprint. Tag-only edits should not require new audio embeddings when unchanged audio can be established.
4. Queue only missing/stale analysis stages, keyed by asset version and pipeline version.
5. Detect file changes during analysis; discard stale work rather than publishing it for the replacement file.
6. Reconcile moves, deletions and Jellyfin rescans; preserve analysis when asset identity survives a path or Jellyfin ID change.
7. Publish successful stages atomically and expose partial analysis coverage to clients.

Filesystem watchers are useful hints, but network shares and missed events require periodic reconciliation. A disconnected mount should not trigger immediate catalogue-wide deletion.

### Decode and segment

Use a robust server decoder such as FFmpeg, producing the exact sample rate, channel layout and preprocessing each model expects. “Decode once” can share source reading, but CLAP's 48 kHz and MuQ's 24 kHz inputs need separate correctly resampled branches. [17, 19, 20]

For the first benchmark, compare:

- One representative crop: cheapest, but can miss an intro, chorus or change of style.
- Three to five distributed model-sized windows: a useful budget compromise.
- Whole-track sliding windows: better coverage, higher decode/inference/storage cost.

Follow each model's published windowing recipe for the reference run; label reduced sampling as an approximation. Do not arbitrarily feed a 30-second waveform into a checkpoint expecting a different context.

Store segment positions and at least a pooled track vector. A normalized mean is a sensible initial aggregation, but can erase changes in long/progressive tracks. Keeping a few representative segment vectors enables later refinement. Separately retained opening/ending features can support transitions.

### Reproducibility and job behavior

Every output needs model name, checkpoint checksum/revision, sample rate, preprocessing revision, crop/pooling policy and feature version. Vectors from different checkpoints are not comparable just because their dimensions match.

Use bounded worker concurrency, reusable loaded models, decoder timeouts, retry budgets and a failed-file state. A corrupt track should not abort a library scan. Avoid multiplying many workers by many inference threads and exhausting the server.

Version upgrades should build a new feature/index generation alongside the old one, validate it, then switch. Keep the old generation available for rollback. The published Spotify framework also emphasizes coordinated embedding versions. [14]

## 7. How recommendations should work

### Stage A: retrieve a broad candidate pool

Retrieve candidates independently from several sources:

- Audio neighbors of one or several seeds.
- Text/audio neighbors for a vibe query.
- Neighbors of the user's relevant taste profiles.
- Related recent-session tracks.
- Unplayed, recently added and long-unheard tracks with a reasonable relevance floor.
- Optional collaborative/ListenBrainz candidates resolved into the local library.

As an experiment, retrieve a few hundred candidates per active source and merge them. Pool sizes depend on library size and filter selectivity; they are tuning parameters, not fixed architecture requirements.

Use cosine similarity for normalized embeddings where appropriate. Separate encoders need separate indexes. For initial source fusion, reciprocal-rank fusion is a useful baseline because scores from different models need not share a scale. A learned or calibrated fusion can follow once we have judgments.

### Stage B: enforce hard constraints

Filter to the current user's visible library, available items, explicit exclusions and requested constraints. Exclude the seed from a Similar Tracks list; station playback can deliberately play the seed first. Suppress duplicate recordings according to user policy.

Apply permission constraints during retrieval where possible and validate again before returning results. If approximate search plus filtering leaves too few results, expand retrieval or use an exact filtered query. Never silently relax access permissions to fill a queue.

### Stage C: rank for the actual mode

An illustrative scoring function is:

```text
score(track) =
    w_audio   * calibrated_audio_relevance
  + w_vibe    * calibrated_vibe_relevance
  + w_taste   * personal_affinity
  + w_session * session_fit
  + w_new     * relevant_novelty
  - w_repeat  * recent_exposure
  - w_reject  * negative_feedback
```

Weights must change by mode. Similar Tracks should emphasize the seed. Personal suggestions should emphasize taste/context. Discovery should increase novelty while preserving relevance. Missing signals need explicit handling rather than pretending they are evidence of dislike.

Start with transparent rules and compare them against baselines. Later, a small ranking/projection model trained on real feedback may outperform replacing the whole encoder.

### Stage D: diversify and sequence

Good radio is not the first 50 nearest vectors. Add:

- Recording deduplication and artist/album cooldowns.
- A configurable familiarity/discovery balance.
- Maximal marginal relevance or a comparable diversity rule.
- A controlled amount of randomness among plausible candidates.
- Anchoring to the initial seed plus recent positive feedback, limiting accidental drift.
- Optional transition scoring after relevance selection.

A sequence objective can penalize large energy/tempo/timbre jumps while preserving a requested energy arc. Harmonic compatibility is optional and confidence-aware. A good song-to-song relationship does not guarantee a good beat-matched crossfade; that also needs beat positions, boundaries and playback support.

For a path from A to B, search a neighbor graph with duplicate and artist constraints, then listen-test the path. A graph-shortest path or attractive 2D map alone does not prove a satisfying musical journey.

## 8. Personalization that makes sense for a home server

### Several profiles, not one average taste

A listener who likes ambient, metal and film scores should not get a single centroid between all three. Cluster positively engaged tracks into a small number of taste regions, with a minimum amount of evidence per region. Keep a separate session profile and decay older evidence.

For “continue this vibe,” emphasize the session and seed. For the home screen, show several taste regions separately. For album suggestions, use representative tracks and multiple artist/album styles instead of averaging an entire diverse discography into one point.

### Feedback to capture

| Signal | Initial interpretation | Caveat |
| --- | --- | --- |
| Favorite / explicit like | Strong positive | Old favorites may belong to a different current mood |
| Manual replay / queue addition | Positive intent | Repeated clicks and sync retries need deduplication |
| Substantial listening / completion | Moderate positive | Autoplay exposure is not necessarily active preference |
| Early explicit skip | Weak/contextual negative | Interruption, seeking and accidental clicks happen |
| “Not this vibe” | Negative for this context | Should not automatically become a permanent dislike |
| Explicit dislike / ban | Strong negative or hard exclusion | Respect whether it applies to song, artist or recording |
| No interaction | Unknown | Unplayed does not mean disliked |

Record start/progress/stop, actual listened intervals, seeks, completion reason, recommendation request ID, source mode and explicit feedback. Count listened time rather than just final playhead position.

Jellyfin totals/favorites can bootstrap the system, but they are not a complete historical event log. Cadenza can submit richer events prospectively. A Jellyfin plugin is useful if we later want consistent capture across other clients, as Harmonie demonstrates. [8]

Log which recommendations were shown and queued, not just what eventually played. Otherwise we cannot distinguish “not exposed” from “exposed and rejected.” Offline event replay needs idempotent event IDs to avoid double counting.

## 9. Service and storage design

### Suggested components

| Component | Initial recommendation | Reason |
| --- | --- | --- |
| API | Python/FastAPI or similarly small HTTP layer | Fits model ecosystem; straightforward JSON contract |
| Analysis | Separate Python worker process/container | Heavy inference should not block requests |
| Decode/tags | FFmpeg + Mutagen or equivalent | Broad server-side format/tag support |
| Inference | ONNX Runtime where validated; PyTorch for research models | CPU-friendly serving with room for experiments |
| Durable storage | PostgreSQL + pgvector | Catalogue, permissions mapping, events, jobs and vectors together |
| Queue | PostgreSQL job table with atomic claims | Avoid another service until it solves a measured problem |
| Desktop | Existing Rust Cadenza client | Receives IDs and continues normal Jellyfin playback |

Python here is a recommendation, not a requirement to rewrite the Rust app. If runtime packaging becomes the main problem, evaluate a Rust API/worker with ONNX or bliss against the same quality benchmark.

### Minimal data model

- `servers`, `libraries`, `assets`, `file_locations`.
- `jellyfin_item_map`: server/item identity to asset, library and availability.
- `recording_groups`: verified duplicate/alternate-version relationships with confidence.
- `analysis_runs`, `analysis_jobs`, `feature_versions`.
- `track_features`, `track_embeddings`, optionally `segment_embeddings`.
- `users`, `events`, `feedback`, `recommendation_exposures`.
- `taste_profiles`, `radio_sessions`, `playlist_snapshots`.

Keep account data keyed by Jellyfin server and user identity, not a globally assumed username. Credentials belong in server configuration/secret storage, not vectors, feature exports or recommendation responses.

### Vector storage choices

| Choice | Good reason to choose it | Cost |
| --- | --- | --- |
| PostgreSQL + pgvector | One transactional store, easy joins and filters | ANN memory/tuning; filtered retrieval needs attention |
| SQLite + matrix/FAISS | Small single-node deployment or prototype | Synchronizing index snapshots with DB updates |
| Qdrant + relational DB | Larger/vector-heavy service with payload filters | Another service and data synchronization boundary |
| Custom IVF/index storage | Very specific measured scale/RAM needs | Significant complexity; not a starting requirement |

pgvector supports exact search plus HNSW and IVFFlat. HNSW has a speed/recall advantage in its documented comparison, with higher memory/build cost. Start with exact search as a quality reference and add ANN when measurements justify it. [22]

FAISS is useful for local exact/approximate experiments. Qdrant supports boolean payload filtering, useful for constrained vector searches. Neither removes the need to verify authorization and catalogue consistency. [23, 24]

For pgvector, verify the installed version's dimension/index limits before choosing a representation. Keep differently shaped model outputs in model-specific tables/partitions or an equivalent explicit scheme. Do not concatenate arbitrary model outputs without normalization, weighting and evaluation.

### Proposed API, not existing endpoints

```text
GET  /v1/capabilities
GET  /v1/analysis/status
POST /v1/admin/scans
GET  /v1/tracks/{jellyfin_item_id}/similar
POST /v1/search/vibe
POST /v1/radio/sessions
POST /v1/radio/sessions/{session_id}/next
GET  /v1/recommendations/home
POST /v1/events
POST /v1/feedback
POST /v1/playlists/preview
```

Authenticate the user and bind their Jellyfin identity server-side; do not trust a request body's `user_id` as authorization. Indexing credentials remain server-side. Heavy scan routes are administrator-only. The concrete authentication contract needs validation against the target Jellyfin deployment before implementation.

Responses should include ordered item IDs, request ID, model/ranker version, analysis coverage, pagination or continuation state, and reason codes such as `similar_audio`, `favorite_seed` or `unheard_neighbor`. Do not expose file paths or imply that a similarity score is a confidence probability.

Cadenza should discover capabilities and fall back to Jellyfin if the companion is absent, a feature is unsupported or the seed is not analyzed. Preserve the difference between a genuine acoustic result and a metadata/random fallback in the UI.

An existing AudioMuse/Harmonie Jellyfin plugin may improve Instant Mix without changing Cadenza's existing call. Verify endpoint interception, response shape and library permissions against the installed versions. Advanced vibe features will need explicit capability/API integration. [2, 8]

## 10. Hardware, storage and indexing cost

Initial analysis is usually the expensive part. Serving recommendations can be much cheaper once features exist. GPU inference is an optional indexing accelerator, not automatically a runtime requirement.

### Vector payload arithmetic

For float32 vectors, raw storage is `tracks × dimensions × 4 bytes`:

| Tracks | One 512-d vector | One 1,280-d vector | Both |
| --- | --- | --- | --- |
| 10,000 | 20.48 MB | 51.20 MB | 71.68 MB |
| 100,000 | 204.80 MB | 512.00 MB | 716.80 MB |
| 1,000,000 | 2.048 GB | 5.120 GB | 7.168 GB |

Decimal units; payload only. These dimensions illustrate possible model choices, not a requirement that every model emits them. Database rows, ANN graphs, metadata, indexes, WAL, backups and segment vectors add overhead. Ten segment vectors per track make that part roughly ten times larger. Model weights and inference activations are additional memory costs.

### Throughput must be measured

```text
estimated_initial_hours = track_count / measured_end_to_end_tracks_per_hour
```

Use a stratified 500–1,000-track scan including long tracks and multiple codecs. Measure decode, inference, DB writes and indexing together on the intended storage. A GPU can be underused if reads from an HDD/NAS are the bottleneck.

Published examples span widely: LMS reports ~1k–25k tracks/hour depending on hardware, Harmonie reports about a second per track on a modern x86 core, and AudioMuse-AI documents an 8 GB RAM minimum for its stack. These use different pipelines and are not directly comparable. [1, 5, 10]

For our first trial, a 4–8-core machine with SSD-backed analysis data and 8–16 GB RAM is a reasonable **test configuration**, not a guaranteed minimum. Begin with one or two workers and measure. Keep music on its existing storage if necessary; put database/index data on SSD. Test ARM package/model support separately if targeting a small NAS or Raspberry Pi.

## 11. Model and dependency selection constraints

Licenses are part of the technical choice because model weights and code can have different terms:

| Component | Verified information | Consequence |
| --- | --- | --- |
| AudioMuse-AI | Repository reports AGPL-3.0 | Review obligations for the intended integration/distribution |
| Jellyfin Harmonie plugin | README states GPL-3.0 | Treat plugin code reuse accordingly |
| Essentia | Published AGPL/commercial licensing information | Evaluate the actual build and dependencies |
| MTG pretrained models | CC BY-NC-SA 4.0; proprietary licensing available | Personal experimentation and commercial redistribution differ |
| MuQ / MuQ-MuLan | MIT code; released weights CC BY-NC 4.0 | Code license does not grant unrestricted model use |
| LAION CLAP | Repository license is CC0 | Check the chosen checkpoint and related artifacts separately |
| DCLAP and other exports | Exact selected artifacts still need review | An ONNX conversion does not erase upstream terms |

Sources: [1, 8, 15, 17, 25]. This is a component-selection note, not a claim that a container or HTTP boundary automatically settles licensing. Record artifact checksums and terms when pinning the deployment.

## 12. How to decide what is actually best

### Benchmark set

Choose 500–1,000 representative tracks for a first pass and expand to a few thousand after a promising result. Include poorly tagged files, instrumental/vocal music, non-English music, multiple versions, live recordings, long tracks and the actual genres the user listens to.

Use several tasks because they measure different things:

1. **Acoustic similarity:** for 30–50 seeds, rate the top ten results. Include cross-artist seeds so same-album retrieval cannot dominate the score.
2. **Vibe retrieval:** 30–50 prompts about mood, instruments, texture and activity, including difficult/ambiguous requests.
3. **Radio:** listen to 30–60-minute sessions and rate relevance, repetition, transitions and drift.
4. **Personal suggestions:** compare against favorites, random tracks and recent plays after enough prospective events exist.
5. **Cold start:** test new files with no plays and new users with a few chosen seeds.

Compare:

- Jellyfin Instant Mix and filtered random baselines.
- AudioMuse-AI and Harmonie as configured products.
- MusiCNN/Discogs-EffNet custom retrieval.
- DCLAP versus full music-CLAP for text search.
- MERT/MuQ/MuQ-MuLan only after the affordable baselines are working.

### Metrics and judgment

- Human relevance at 10, pairwise preference and blinded playlist judgments.
- Per-user chronological holdout NDCG/Recall when enough behavior exists.
- Library/artist coverage, duplicate rate, exposure concentration and relevant novelty.
- Prompt/constraint satisfaction and whole-session coherence.
- Indexing tracks/hour, peak RAM/VRAM, disk use, p50/p95 request latency.
- ANN recall compared with exact search, including heavily filtered queries.

Prevent leakage: group alternate encodes/duplicate recordings and distinguish same-album/artist matches when evaluating generalization. Fit scalers, profiles and learned weights using training-period data only. Do not report offline next-play accuracy as proof of user satisfaction.

All initially suggested budgets, worker counts, candidate counts and scoring weights are hypotheses. No model or deployment was benchmarked in this research task.

### Proposed acceptance gates

- Similar Tracks is preferred to current Instant Mix in a blinded local test.
- Every returned ID is playable and visible to the requester; restricted libraries never leak.
- New files become usable without retraining a behavior model.
- A failed decode or interrupted scan resumes cleanly.
- The system remains useful during partial indexing and companion outages.
- Saved playlists preserve the requested ordering and user ownership.
- The chosen hardware meets a measured latency/throughput budget agreed before implementation.

## 13. Practical sequence for later implementation

1. **Run a bake-off first.** Trial AudioMuse-AI and Harmonie on the same representative library subset. Record quality, resource use, direct-file behavior and Jellyfin compatibility.
2. **Choose reuse or custom based on gaps.** Prefer an adapter to an existing engine if it already gives the desired results. A custom service is justified by measured quality, deployment or API needs.
3. **Establish catalogue identity and incremental scanning.** Read-only mounts, Jellyfin mapping, durable stage-specific jobs and one versioned music encoder.
4. **Ship Similar Tracks and seeded radio.** Add deduplication, visibility filters, artist cooldowns and fallback behavior before personal ranking complexity.
5. **Add vibe search.** Paired text/audio encoder, structured controls and a prompt benchmark.
6. **Capture useful events.** Then build multiple taste profiles, personal mixes and rediscovery.
7. **Improve only where measurements justify it.** Heavier embeddings, metric learning, external collaborative candidates, lyrics and advanced sequencing are follow-on experiments.

This sequence is a recommendation for future work, not an implementation commitment or a claim that these stages are already complete.

## 14. Open questions before building

- How many tracks, how much audio duration, and which languages/genres dominate?
- Which CPU, RAM, GPU and storage will host it? Is music on a local disk or network share?
- Are the worker and Jellyfin paths identical, or do they need mapping?
- Is this a personal-only deployment or something intended for wider distribution/commercial use?
- Should recommendations work across all Jellyfin clients or only Cadenza initially?
- Is optional ListenBrainz/Last.fm enrichment wanted, or must operation stay entirely local?
- Does “similar” mean similar production, melody, mood, rhythm, or overall listening feel? Several controls may be better than one opaque mode.
- Should live versions/remasters/covers be suppressed, grouped or freely mixed?

## 15. Conclusion

The direct-file server is a strong foundation. It lets the system discover relationships even when tags are poor, analyze new music before any listening history exists, and keep serving inexpensive recommendations after indexing.

The best next step is a measured **AudioMuse-AI versus Harmonie bake-off**, with a model-adapter design ready if a custom engine is needed. The long-term target is a hybrid system: music embeddings for sound, paired audio/text embeddings for vibes, user/session profiles for relevance, and deliberate diversity/sequencing for a queue that feels good to listen to.

The remaining uncertainty is which combination works best for this actual collection and hardware. Public benchmarks and feature lists help form a shortlist; they do not replace listening tests.

## References

Accessed 17 November 2026. Repository links describe the inspected default-branch documentation/source and may change. Project performance statements are attributed, not independently reproduced. Closed-source systems are described only to the extent disclosed publicly.

1. **AudioMuse-AI — project README, features, deployment and hardware.** https://github.com/NeptuneHub/AudioMuse-AI
2. **AudioMuse-AI Jellyfin plugin — integration and endpoint examples.** https://github.com/NeptuneHub/audiomuse-ai-plugin
3. **AudioMuse-AI — Architecture.** https://github.com/NeptuneHub/AudioMuse-AI/blob/main/docs/ARCHITECTURE.md
4. **AudioMuse-AI — Algorithm description.** https://github.com/NeptuneHub/AudioMuse-AI/blob/main/docs/ALGORITHM.md
5. **Harmonie — direct-file analysis service.** https://github.com/mxschll/harmonie
6. **Jellyfin — MusicManager source.** https://github.com/jellyfin/jellyfin/blob/master/Emby.Server.Implementations/Library/MusicManager.cs
7. **AcoustID — Chromaprint.** https://acoustid.org/chromaprint
8. **Jellyfin Harmonie — plugin, playlist behavior and listening data.** https://github.com/mxschll/jellyfin-harmonie
9. **Plex Support — Sonic Analysis for Music.** https://support.plex.tv/articles/sonic-analysis-music/
10. **LMS — recommendation modes and reported extraction speeds.** https://github.com/epoupon/lms
11. **bliss-rs — analysis, playlist generation, decoders and metric learning.** https://github.com/Polochon-street/bliss-rs
12. **ListenBrainz — Recommendation API.** https://listenbrainz.readthedocs.io/en/latest/users/api/recommendation.html
13. **MetaBrainz — Troi Playlisting Engine and local content resolution.** https://github.com/metabrainz/troi-recommendation-playground
14. **Spotify Research (2025) — Generalized user representations for large-scale recommendations.** https://research.atspotify.com/2025/9/generalized-user-representations-for-large-scale-recommendations
15. **Essentia — pretrained model catalogue, representations and task heads.** https://essentia.upf.edu/models.html
16. **MERT — official MERT-v1-95M model card.** https://huggingface.co/m-a-p/MERT-v1-95M
17. **Tencent AI Lab — MuQ and MuQ-MuLan, official repository.** https://github.com/tencent-ailab/MuQ ; paper: https://arxiv.org/abs/2501.01108
18. **Tamm and Aljanaki (2026) — Adopting State-of-the-Art Pretrained Audio Representations for Music Recommender Systems.** https://arxiv.org/abs/2604.23077 ; full text: https://arxiv.org/html/2604.23077v1
19. **LAION — CLAP, official repository and music checkpoints.** https://github.com/LAION-AI/CLAP ; paper: https://arxiv.org/abs/2211.06687
20. **AudioMuse-AI — DCLAP, official repository and inference recipe.** https://github.com/NeptuneHub/AudioMuse-AI-DCLAP
21. **Implicit — ALS, BPR and item-neighbor implementations.** https://github.com/benfred/implicit
22. **pgvector — exact search, HNSW, IVFFlat and filtering.** https://github.com/pgvector/pgvector
23. **Meta — FAISS documentation.** https://github.com/facebookresearch/faiss/wiki
24. **Qdrant — filtering documentation.** https://qdrant.tech/documentation/search/filtering/
25. **Essentia licensing and LAION CLAP repository license.** https://essentia.upf.edu/licensing_information.html ; https://github.com/LAION-AI/CLAP/blob/main/LICENSE
