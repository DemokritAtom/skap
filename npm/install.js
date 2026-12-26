#!/usr/bin/env node
/**
 * npm postinstall hook: fetch the native binary right away.
 *
 * Failing here must not break `npm install`; the launcher (bin/skap) retries
 * on first start.
 */
'use strict';

const { install } = require('./lib/download');

install().catch((err) => {
  console.error(`[skap] Download fehlgeschlagen: ${err.message}`);
  console.error('[skap] wird beim ersten Start von skap erneut versucht');
});
