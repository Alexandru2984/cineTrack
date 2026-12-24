import type { Locale } from '@/lib/i18n';

type Text = Record<Locale, string>;

export interface NewsFeature {
  key: string;
  title: Text;
  body: Text;
  /** Where the feature is, for the button under it. */
  to: string;
}

export interface NewsRelease {
  /** The day it reached the site, YYYY-MM-DD. */
  date: string;
  features?: NewsFeature[];
  fixes?: Text[];
}

/**
 * What the "What's new" page says, newest first.
 *
 * Written for members: what they can do now, and what stopped bothering them.
 * Security fixes, builds, and everything else nobody would notice belong in
 * CHANGELOG.md. A feature is added here in the pull request that ships it; if it
 * is worth announcing on the home page, LATEST_NEWS in `store/news.ts` and the
 * `news.card*` texts change with it.
 */
export const NEWS: NewsRelease[] = [
  {
    date: '2026-12-25',
    fixes: [
      {
        en: 'The menu fits the window on tablets and small laptops.',
        ro: 'Meniul încape în ecran pe tablete și laptopuri mici.',
      },
    ],
  },
  {
    date: '2026-12-22',
    features: [
      {
        key: 'recap',
        title: { en: 'Your 2026 in film and TV', ro: 'Anul tău în filme și seriale' },
        body: {
          en: 'The hours, the binges, and the titles of the year, one at a time on the whole screen. Send it as a picture, or with a link that works only if you turn it on.',
          ro: 'Orele, maratoanele și titlurile lui 2026, pe rând, pe tot ecranul. Îl trimiți ca imagine sau printr-un link care merge doar dacă îl pornești tu.',
        },
        to: '/wrapped',
      },
      {
        key: 'tonight',
        title: { en: 'What do I watch tonight?', ro: 'Ce văd diseară?' },
        body: {
          en: 'Three picks from your own list, on the home page: a film, a new series, and one to go on with, each with the reason it is there.',
          ro: 'Trei propuneri din lista ta, pe prima pagină: un film, un serial nou și unul de continuat, fiecare cu motivul pentru care e acolo.',
        },
        to: '/',
      },
      {
        key: 'services',
        title: { en: 'Your streaming services', ro: 'Platformele tale de streaming' },
        body: {
          en: 'Tick the ones you have and the picks for tonight start with what you can play right away. You are told when something on your list arrives on one of them.',
          ro: 'Le bifezi pe cele pe care le ai, iar propunerile pentru diseară încep cu ce poți porni pe loc. Te anunțăm când ceva din lista ta apare pe una dintre ele.',
        },
        to: '/settings#services',
      },
      {
        key: 'together',
        title: { en: 'Something to watch together', ro: 'Ce vedem împreună?' },
        body: {
          en: 'Pick a friend in “What do I watch tonight?”. First comes what is on both lists, then what is on yours and new to them. It works for two people who follow each other.',
          ro: 'Alegi un prieten în „Ce văd diseară?”. Întâi vine ce e pe ambele liste, apoi ce e pe a ta și e nou pentru el sau ea. Merge între doi oameni care se urmăresc reciproc.',
        },
        to: '/',
      },
      {
        key: 'import',
        title: {
          en: 'Import from Letterboxd, IMDb, and MyAnimeList',
          ro: 'Import din Letterboxd, IMDb și MyAnimeList',
        },
        body: {
          en: 'Send the file you exported there, as it is. It adds to your library and replaces nothing in it.',
          ro: 'Trimiți fișierul exportat de acolo, așa cum e. Se adaugă la biblioteca ta și nu înlocuiește nimic din ea.',
        },
        to: '/settings#import',
      },
      {
        key: 'tidy',
        title: { en: 'An easier start, and a tidier list', ro: 'Un început mai ușor și o listă în ordine' },
        body: {
          en: 'A new account taps what it has seen on a wall of posters. In your library, titles left untouched for two months are brought up one at a time: keep, pause, or drop.',
          ro: 'Un cont nou alege ce a văzut deja dintr-un perete de postere. Iar în bibliotecă te întrebăm pe rând de titlurile neatinse de două luni: continui, pui pe pauză sau renunți.',
        },
        to: '/tracking',
      },
      {
        key: 'picture',
        title: { en: 'Send a title as a picture', ro: 'Trimite un titlu ca imagine' },
        body: {
          en: 'The page of a film, a series, or an episode can make a picture of it, ready for WhatsApp or Instagram.',
          ro: 'Din pagina unui film, a unui serial sau a unui episod faci o imagine gata de trimis pe WhatsApp sau Instagram.',
        },
        to: '/tracking',
      },
    ],
    fixes: [
      {
        en: 'A finished title has ten stars on its page, for whoever wants to rate it.',
        ro: 'Un titlu terminat are zece stele pe pagina lui, pentru cine vrea să-i dea notă.',
      },
      {
        en: 'A paused series no longer shows up in Up Next.',
        ro: 'Un serial pus pe pauză nu mai apare la „Urmează”.',
      },
      {
        en: 'Rating a title you finished long ago no longer marks it as watched today.',
        ro: 'O notă dată unui titlu terminat demult nu îl mai trece ca văzut azi.',
      },
      {
        en: 'Marking a whole series at once no longer fills the recap with hundreds of hours in one day.',
        ro: 'Un serial marcat tot odată nu mai umple recap-ul cu sute de ore într-o singură zi.',
      },
      {
        en: 'The recap says Anime for Japanese animation, like the library does.',
        ro: 'Recap-ul spune Anime la animația japoneză, la fel ca biblioteca.',
      },
    ],
  },
  {
    date: '2026-12-20',
    fixes: [
      {
        en: 'The site has about 15% less to download when you first open it.',
        ro: 'Site-ul are cu vreo 15% mai puțin de descărcat la prima deschidere.',
      },
    ],
  },
];
