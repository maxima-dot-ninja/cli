---
name: ahref
description: >
  The owner's Ahrefs account — Domain Rating, backlinks, organic keywords, top pages, keyword
  research, batch analysis, Site Audit, content gaps and units left, plus every API v3 endpoint
  through a raw call.
binary: ahref
version: 0.1.0
tools:
  - name: ahref_domain_rating
    description: >
      Domain Rating (0 to 100) and Ahrefs Rank for one domain or URL, as of today. Reach for this
      first when the owner asks how strong or authoritative a site is.
    argv: [site-explorer, domain-rating, "{{target}}", "{{json?:--json}}"]
    timeout_ms: 60000
    input:
      type: object
      required: [target]
      properties:
        target:
          type: string
          description: a domain such as ahrefs.com, or a full URL
        json:
          type: boolean
          description: the raw JSON instead of labelled lines

  - name: ahref_metrics
    description: >
      One site's organic and paid search numbers as of today: monthly organic traffic, organic
      keywords, keywords in the top 3, organic traffic value, and the same for paid. Values are in
      USD cents.
    argv: [site-explorer, metrics, "{{target}}", [--mode, "{{mode?}}"], "{{json?:--json}}"]
    timeout_ms: 60000
    input:
      type: object
      required: [target]
      properties:
        target:
          type: string
        mode:
          type: string
          enum: [exact, prefix, domain, subdomains]
          description: how much of the site counts; see "Targets" below
        json:
          type: boolean

  - name: ahref_backlinks
    description: >
      Live backlinks to a domain or URL, strongest referring site first: Domain Rating and URL
      Rating of the linking page, the linking URL, the target URL, the anchor text, whether it is
      dofollow, and when Ahrefs first saw it. Pass history all_time to include lost links.
    argv:
      - site-explorer
      - backlinks
      - "{{target}}"
      - [--limit, "{{limit?}}"]
      - [--where, "{{where?}}"]
      - [--mode, "{{mode?}}"]
      - [--history, "{{history?}}"]
      - "{{json?:--json}}"
    timeout_ms: 90000
    input:
      type: object
      required: [target]
      properties:
        target:
          type: string
        limit:
          type: integer
          description: how many backlinks; each row costs units
          default: 50
        where:
          type: object
          additionalProperties: true
          description: >
            an Ahrefs filter, such as {"field":"is_dofollow","is":["eq",true]}; see "Filters" below
        mode:
          type: string
          enum: [exact, prefix, domain, subdomains]
        history:
          type: string
          description: live (the default), all_time, or since:YYYY-MM-DD
        json:
          type: boolean
          description: the raw JSON, with no column cut short

  - name: ahref_organic_keywords
    description: >
      The keywords a domain or URL ranks for in Google, most traffic first: the keyword, its best
      position, search volume, keyword difficulty, the traffic it brings, and the ranking URL.
    argv:
      - site-explorer
      - organic-keywords
      - "{{target}}"
      - [--country, "{{country?}}"]
      - [--limit, "{{limit?}}"]
      - [--mode, "{{mode?}}"]
      - "{{json?:--json}}"
    timeout_ms: 90000
    input:
      type: object
      required: [target]
      properties:
        target:
          type: string
        country:
          type: string
          description: a two-letter country code such as us or gb; every country when left out
        limit:
          type: integer
          default: 50
        mode:
          type: string
          enum: [exact, prefix, domain, subdomains]
        json:
          type: boolean

  - name: ahref_top_pages
    description: >
      A site's pages, most organic traffic first: the URL, its traffic, how many keywords it ranks
      for, its top keyword and that keyword's position, and its referring domains.
    argv:
      - site-explorer
      - top-pages
      - "{{target}}"
      - [--limit, "{{limit?}}"]
      - [--mode, "{{mode?}}"]
      - "{{json?:--json}}"
    timeout_ms: 90000
    input:
      type: object
      required: [target]
      properties:
        target:
          type: string
        limit:
          type: integer
          default: 50
        mode:
          type: string
          enum: [exact, prefix, domain, subdomains]
        json:
          type: boolean

  - name: ahref_keywords_overview
    description: >
      Keywords Explorer numbers for one keyword or several: monthly search volume in the country,
      global volume, keyword difficulty, CPC in USD cents, traffic potential and parent topic.
      Several keywords go in one string, separated by commas.
    argv: [keywords-explorer, overview, "{{keyword}}", [--country, "{{country?}}"], "{{json?:--json}}"]
    timeout_ms: 60000
    input:
      type: object
      required: [keyword]
      properties:
        keyword:
          type: string
          description: one keyword, or several separated by commas
        country:
          type: string
          default: us
        json:
          type: boolean

  - name: ahref_matching_terms
    description: >
      Keyword ideas that contain the words of a seed keyword, biggest volume first, with the same
      columns as ahref_keywords_overview.
    argv:
      - keywords-explorer
      - matching-terms
      - "{{keyword}}"
      - [--country, "{{country?}}"]
      - [--limit, "{{limit?}}"]
      - "{{json?:--json}}"
    timeout_ms: 90000
    input:
      type: object
      required: [keyword]
      properties:
        keyword:
          type: string
        country:
          type: string
          default: us
        limit:
          type: integer
          default: 50
        json:
          type: boolean

  - name: ahref_related_terms
    description: >
      Keyword ideas the top-ranking pages for a seed keyword also rank for, biggest volume first,
      with the same columns as ahref_keywords_overview.
    argv:
      - keywords-explorer
      - related-terms
      - "{{keyword}}"
      - [--country, "{{country?}}"]
      - [--limit, "{{limit?}}"]
      - "{{json?:--json}}"
    timeout_ms: 90000
    input:
      type: object
      required: [keyword]
      properties:
        keyword:
          type: string
        country:
          type: string
          default: us
        limit:
          type: integer
          default: 50
        json:
          type: boolean

  - name: ahref_batch_analysis
    description: >
      Up to 100 domains or URLs side by side in one call: Domain Rating, URL Rating, backlinks,
      referring domains, organic keywords and organic traffic for each. Reach for this instead of
      calling ahref_domain_rating once per site.
    argv: [batch-analysis, "{{targets}}", "{{json?:--json}}"]
    timeout_ms: 130000
    input:
      type: object
      required: [targets]
      properties:
        targets:
          type: array
          items:
            type: string
          minItems: 1
          maxItems: 100
          description: domains or URLs
        json:
          type: boolean

  - name: ahref_site_audit_projects
    description: >
      Every Site Audit project in the workspace with its id, name, URL, health score, the number
      of URLs with errors, warnings and notices, and when its last crawl finished. Call this first
      to find the project_id that ahref_site_audit_issues needs.
    argv: [site-audit, projects, "{{json?:--json}}"]
    timeout_ms: 60000
    input:
      type: object
      properties:
        json:
          type: boolean

  - name: ahref_site_audit_issues
    description: >
      One Site Audit project's issues from its last crawl: the issue, its importance (Error,
      Warning or Notice), its category, how many URLs have it, how many were added and how many were
      fixed since the crawl before.
    argv: [site-audit, issues, "{{project_id}}", "{{json?:--json}}"]
    timeout_ms: 60000
    input:
      type: object
      required: [project_id]
      properties:
        project_id:
          type: integer
          description: the project's id, as ahref_site_audit_projects lists it
        json:
          type: boolean

  - name: ahref_content_gap
    description: >
      Keywords at least one competitor ranks for and the owner's site does not, biggest volume
      first, with volume, keyword difficulty, how many competitors rank, and each competitor's
      position. Needs the Enterprise plan; any other plan answers Forbidden.
    argv:
      - competitive-analysis
      - content-gap
      - "{{target}}"
      - "{{competitors}}"
      - [--country, "{{country?}}"]
      - [--limit, "{{limit?}}"]
      - "{{json?:--json}}"
    timeout_ms: 130000
    input:
      type: object
      required: [target, competitors]
      properties:
        target:
          type: string
          description: the owner's site
        competitors:
          type: array
          items:
            type: string
          minItems: 1
          maxItems: 20
        country:
          type: string
          default: us
        limit:
          type: integer
          default: 50
        json:
          type: boolean

  - name: ahref_subscription_info
    description: >
      The plan, the units the workspace and this key have used and may use, when usage resets, and
      when the key expires. It costs no units. Reach for this when a call answers Forbidden, or
      before a big batch of reports.
    argv: [subscription-info, "{{json?:--json}}"]
    timeout_ms: 60000
    input:
      type: object
      properties:
        json:
          type: boolean

  - name: ahref_call
    description: >
      Call any Ahrefs API v3 endpoint directly and get the JSON back. Reach for this when the named
      tools don't cover it: referring domains, anchors, broken backlinks, history charts, Rank
      Tracker, SERP overview, Brand Radar, Web Analytics, Search Console. "Every endpoint" below
      lists them all. For a GET, params are the query parameters; for anything else, the JSON body.
      Most POSTs only read. A POST, PUT, PATCH or DELETE to management CHANGES THE ACCOUNT, and one to
      social-media PUBLISHES A POST; both need confirm true, which you may only set when the owner
      has just told you to do this exact thing — never on your own initiative, never to retry past
      a refusal.
    argv: [call, "{{method}}", "{{tool}}", "{{endpoint}}", "{{params?}}", "{{confirm?:--yes}}"]
    timeout_ms: 130000
    error_hint: >
      If this failed asking for confirmation, that is because the call changes the Ahrefs account or
      publishes a post, and there is nobody at this keyboard to answer. Re-run it with confirm true —
      but only after the owner has said yes to this exact call in this conversation.
    input:
      type: object
      required: [method, tool, endpoint]
      properties:
        method:
          type: string
          enum: [GET, POST, PUT, PATCH, DELETE]
        tool:
          type: string
          enum:
            - site-explorer
            - keywords-explorer
            - site-audit
            - rank-tracker
            - batch-analysis
            - competitive-analysis
            - serp-overview
            - brand-radar
            - web-analytics
            - gsc
            - content-helper
            - social-media
            - management
            - public
            - subscription-info
        endpoint:
          type: string
          description: the endpoint within the tool, such as refdomains or anchors
        params:
          type: object
          additionalProperties: true
          description: >
            the query parameters for a GET, such as {"target":"ahrefs.com","select":"domain,domain_rating","limit":20},
            or the JSON body for anything else
        confirm:
          type: boolean
          description: >
            required for a write to management or social-media; only ever true when the owner has
            just said yes
---

# ahref

Ahrefs API v3 from the terminal. Every named tool only reads. `ahref_call` reaches every endpoint,
and the only calls it holds back are writes to `management` and `social-media`.

## Units

Every report except `ahref_subscription_info` spends the workspace's API units. Ahrefs bills per
row, and some fields cost 5 or 10 units each, such as traffic, volume and difficulty. **The
`limit` is what sets the cost**, so ask for the rows the question needs and no more. The named
tools default to 50 rows. A call answering Forbidden usually means the plan lacks that report or
the units ran out, and `ahref_subscription_info` tells you which.

## Targets

A target is a domain or a URL. `mode` says how much of it counts:

- `subdomains` is the whole site with every subdomain. A bare domain gets this unless `mode` says
  otherwise.
- `domain` is the domain without its subdomains.
- `prefix` is every URL under a path, such as one blog folder.
- `exact` is one URL. A target with a path gets this unless `mode` says otherwise.

Reports that take a date use today's, which gives the newest data. For a past date, use
`ahref_call` with `date` set to `YYYY-MM-DD`.

## Reading the numbers

- Domain Rating and URL Rating run from 0 to 100.
- Traffic is estimated monthly visits from Google.
- Money comes in **USD cents**: CPC, organic traffic value and paid cost. Divide by 100 before you
  say a dollar figure.
- KD is keyword difficulty from 0 to 100.

## Filters

`where` takes an Ahrefs filter. One condition looks like `{"field":"domain_rating_source","is":["gte",50]}`.
Combine conditions with `{"and":[…]}`, `{"or":[…]}` or `{"not":…}`. The tests are `eq`, `neq`,
`gt`, `gte`, `lt`, `lte`, `substring`, `isubstring`, `phrase_match`, `prefix`, `suffix` and
`regex`, plus the bare words `"empty"` and `"is_null"`. A `where` names fields its own way, which
can differ from the field names in the answer. The full grammar is at
https://docs.ahrefs.com/api/docs/filter-syntax.

## Every endpoint

`ahref_call` takes these as `tool` and `endpoint`. Each one is a GET unless it says otherwise.
Most list endpoints need `select`, a comma-separated list of fields, and many need `date`.

- **site-explorer**: domain-rating, backlinks-stats, outlinks-stats, metrics, ai-responses-count,
  refdomains-history, domain-rating-history, url-rating-history, pages-history, metrics-history,
  keywords-history, metrics-by-country, total-search-volume-history, all-backlinks,
  broken-backlinks, refdomains, anchors, linkeddomains, linked-anchors-external,
  linked-anchors-internal, organic-keywords, organic-competitors, top-pages, pages-by-traffic,
  keyword-lists, paid-pages, pages-by-backlinks, pages-by-internal-links, crawled-pages. The
  traffic-* endpoints are POSTs and need the Traffic Analytics add-on: traffic-metrics, -chart,
  -channels, -sources, -utm-params, -referring-websites, -referring-subdomains, -referring-pages,
  -geography, -search-terms, -top-pages, -landing-pages, -previous-pages, -previous-websites,
  -page-classifications, -audience-overlap and -competitor-overlap.
- **keywords-explorer**: overview, volume-history, volume-by-country, matching-terms,
  related-terms, search-suggestions, service-notices.
- **serp-overview**: serp-overview.
- **rank-tracker**: overview, competitors-overview, competitors-pages, competitors-domains,
  competitors-stats, serp-overview.
- **site-audit**: projects, issues, page-explorer, page-content.
- **batch-analysis**: batch-analysis (POST).
- **competitive-analysis**: content-gap, link-intersect-refdomains and link-intersect-refpages,
  all POSTs.
- **brand-radar**: ai-responses, impressions-overview, mentions-overview, sov-overview,
  impressions-history, mentions-history, sov-history, cited-pages and cited-domains, each as a GET
  or a POST. citations-overview, citations-history, topics and web-pages are POST only.
- **web-analytics**: stats and chart, then browsers, browser-versions, cities, continents,
  countries, devices, entry-pages, exit-pages, languages, operating-systems,
  operating-systems-versions, source-channels, sources, referrers, top-pages and utm-params, each
  with a matching `-chart` endpoint.
- **gsc** (Google Search Console): performance-history, positions-history, pages-history,
  performance-by-device, metrics-by-country, ctr-by-position, performance-by-position,
  keyword-history, keywords, page-history, pages, anonymous-queries.
- **content-helper**: topics.
- **social-media**: channels, authors, activity-history, posts, channel-metrics, post-metrics.
  `post` as a POST, PATCH or DELETE publishes, edits or removes a real post.
- **management**: projects, project-keywords, keyword-lists, keyword-list-keywords,
  project-competitors, locations, brand-radar-prompts, brand-radar-reports. Their POST, PUT, PATCH
  and DELETE forms change the account.
- **public**: crawler-ips, crawler-ip-ranges, domain-rating-free, domain-rating-top-domains.
- **subscription-info**: limits-and-usage, which is free.

The full reference, with every parameter and field, is at https://docs.ahrefs.com/reference and
the spec is at https://docs.ahrefs.com/openapi.json. Ahrefs changes the API most weeks, so when a
parameter is refused, check the reference before you guess again.

## Finish it — never hand it back

A question about a site or a keyword is answered with what a tool returned in THIS turn, with the
target, country and date named — never with "I can't reach Ahrefs." When a report answers
Forbidden, say which plan or add-on it needs. Every named tool only reads. A write to `management`
or `social-media` through `ahref_call` needs the owner's say-so first: a social-media POST puts a
real post in front of the public, and a management DELETE removes a project or a keyword list for
good.
