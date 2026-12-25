'use strict';
// GeoIP state, miniature SVG country flags, interactive HiDPI world map, and Settings UI.
const geoMap = Object.create(null);
let geoStatusInfo = {
  mode: 'local', online_enabled: true, db_path: null, db_name: null, db_type: null,
  db_built_at: null, db_size: 0, cache_count: 0, pending_count: 0,
  downloading: false, download_kind: null, downloaded: 0, total: 0, speed_bps: 0, error: null
};
let mapPeriod = 'live'; // 'live' | '1' | '7' | '30'
let mapMetric = 'total'; // 'total' | 'rx' | 'tx' | 'ips' | 'speed'
let mapShowArcs = true;
let mapSelectedCode = '';
let mapHistory = null; // { period, result, error }
let mapHover = null; // { kind: 'country'|'node', code, node, x, y }
let mapTransform = { scale: 1, tx: 0, ty: 0 };
let mapDragging = null;
let mapLastAgg = null;
let activeHostDetailIp = '';

const GEO_FLAGS = {
  CN: '<rect width="24" height="16" fill="#de2910"/><circle cx="5.2" cy="4.8" r="1.8" fill="#ffde00"/><circle cx="8.6" cy="2.6" r=".6" fill="#ffde00"/><circle cx="9.8" cy="4.1" r=".6" fill="#ffde00"/><circle cx="9.6" cy="6.1" r=".6" fill="#ffde00"/><circle cx="8.3" cy="7.4" r=".6" fill="#ffde00"/>',
  US: '<rect width="24" height="16" fill="#fff"/><path d="M0 1h24M0 3.5h24M0 6h24M0 8.5h24M0 11h24M0 13.5h24M0 15.5h24" stroke="#b22234" stroke-width="1.3"/><rect width="10.5" height="8.6" fill="#3c3b6e"/><path d="M2 2h1M4.5 2h1M7 2h1M3.2 4h1M5.8 4h1M8.2 4h1M2 6h1M4.5 6h1M7 6h1" stroke="#fff" stroke-width="1"/>',
  JP: '<rect width="24" height="16" fill="#fff"/><circle cx="12" cy="8" r="4.3" fill="#bc002d"/>',
  HK: '<rect width="24" height="16" fill="#de2910"/><circle cx="12" cy="8" r="3.4" fill="none" stroke="#fff" stroke-width="1.5" stroke-dasharray="2 1.4"/><circle cx="12" cy="8" r="1" fill="#fff"/>',
  TW: '<rect width="24" height="16" fill="#fe0000"/><rect width="12" height="8.5" fill="#000095"/><circle cx="6" cy="4.25" r="2.2" fill="#fff"/>',
  MO: '<rect width="24" height="16" fill="#00785e"/><path d="M8 11c1.5-2.5 6.5-2.5 8 0" fill="#fff"/><circle cx="12" cy="6" r="1" fill="#ffde00"/>',
  SG: '<rect width="24" height="8" fill="#ef3340"/><rect y="8" width="24" height="8" fill="#fff"/><circle cx="6.2" cy="4.1" r="2.4" fill="#fff"/><circle cx="7.1" cy="4.1" r="2.1" fill="#ef3340"/>',
  KR: '<rect width="24" height="16" fill="#fff"/><circle cx="12" cy="8" r="3.6" fill="#cd2e3a"/><path d="M8.4 8a3.6 3.6 0 0 0 7.2 0a1.8 1.8 0 0 1-3.6 0a1.8 1.8 0 0 0-3.6 0Z" fill="#0047a0"/>',
  GB: '<rect width="24" height="16" fill="#012169"/><path d="M0 0l24 16M24 0L0 16" stroke="#fff" stroke-width="3"/><path d="M0 0l24 16M24 0L0 16" stroke="#c8102e" stroke-width="1.3"/><path d="M12 0v16M0 8h24" stroke="#fff" stroke-width="4.5"/><path d="M12 0v16M0 8h24" stroke="#c8102e" stroke-width="2.5"/>',
  DE: '<rect width="24" height="5.4" fill="#111"/><rect y="5.3" width="24" height="5.4" fill="#dd0000"/><rect y="10.7" width="24" height="5.3" fill="#ffce00"/>',
  FR: '<rect width="8" height="16" fill="#002395"/><rect x="8" width="8" height="16" fill="#fff"/><rect x="16" width="8" height="16" fill="#ed2939"/>',
  NL: '<rect width="24" height="5.4" fill="#ae1c28"/><rect y="5.3" width="24" height="5.4" fill="#fff"/><rect y="10.7" width="24" height="5.3" fill="#21468b"/>',
  RU: '<rect width="24" height="5.4" fill="#fff"/><rect y="5.3" width="24" height="5.4" fill="#0039a6"/><rect y="10.7" width="24" height="5.3" fill="#d52b1e"/>',
  CA: '<rect width="6" height="16" fill="#d80621"/><rect x="6" width="12" height="16" fill="#fff"/><rect x="18" width="6" height="16" fill="#d80621"/><path d="M12 4l1.2 3 2.5-.5-1.4 2.3 1.4 1.2-2.7.2-.4 2h-1.2l-.4-2-2.7-.2 1.4-1.2-1.4-2.3 2.5.5Z" fill="#d80621"/>',
  AU: '<rect width="24" height="16" fill="#00008b"/><rect width="11" height="8" fill="#012169"/><path d="M0 0l11 8M11 0L0 8" stroke="#fff" stroke-width="1.4"/><path d="M5.5 0v8M0 4h11" stroke="#fff" stroke-width="2.2"/><path d="M5.5 0v8M0 4h11" stroke="#c8102e" stroke-width="1.1"/><circle cx="17.5" cy="5" r="1" fill="#fff"/><circle cx="19.5" cy="8" r="1" fill="#fff"/><circle cx="17" cy="11.5" r="1.2" fill="#fff"/><circle cx="5.5" cy="12" r="1.5" fill="#fff"/>',
  IN: '<rect width="24" height="5.4" fill="#ff9933"/><rect y="5.3" width="24" height="5.4" fill="#fff"/><rect y="10.7" width="24" height="5.3" fill="#138808"/><circle cx="12" cy="8" r="1.7" fill="none" stroke="#000080" stroke-width=".8"/>',
  BR: '<rect width="24" height="16" fill="#009c3b"/><polygon points="12,2.2 21.2,8 12,13.8 2.8,8" fill="#ffdf00"/><circle cx="12" cy="8" r="3" fill="#002776"/>',
  IE: '<rect width="8" height="16" fill="#169b62"/><rect x="8" width="8" height="16" fill="#fff"/><rect x="16" width="8" height="16" fill="#ff883e"/>',
  IT: '<rect width="8" height="16" fill="#009246"/><rect x="8" width="8" height="16" fill="#fff"/><rect x="16" width="8" height="16" fill="#ce2b37"/>',
  ES: '<rect width="24" height="4" fill="#aa151b"/><rect y="4" width="24" height="8" fill="#f1bf00"/><rect y="12" width="24" height="4" fill="#aa151b"/>',
  SE: '<rect width="24" height="16" fill="#006aa7"/><path d="M8.5 0v16M0 8h24" stroke="#fecc00" stroke-width="3"/>',
  NO: '<rect width="24" height="16" fill="#ba0c2f"/><path d="M8.5 0v16M0 8h24" stroke="#fff" stroke-width="3.6"/><path d="M8.5 0v16M0 8h24" stroke="#00205b" stroke-width="1.8"/>',
  FI: '<rect width="24" height="16" fill="#fff"/><path d="M8.5 0v16M0 8h24" stroke="#003580" stroke-width="3.2"/>',
  DK: '<rect width="24" height="16" fill="#c60c30"/><path d="M8.5 0v16M0 8h24" stroke="#fff" stroke-width="2.6"/>',
  CH: '<rect width="24" height="16" fill="#d52b1e"/><path d="M12 3.8v8.4M7.8 8h8.4" stroke="#fff" stroke-width="2.8"/>',
  PL: '<rect width="24" height="8" fill="#fff"/><rect y="8" width="24" height="8" fill="#dc143c"/>',
  UA: '<rect width="24" height="8" fill="#005bbb"/><rect y="8" width="24" height="8" fill="#ffd500"/>',
  BE: '<rect width="8" height="16" fill="#111"/><rect x="8" width="8" height="16" fill="#fdda24"/><rect x="16" width="8" height="16" fill="#ef3340"/>',
  AT: '<rect width="24" height="5.4" fill="#ed2939"/><rect y="5.3" width="24" height="5.4" fill="#fff"/><rect y="10.7" width="24" height="5.3" fill="#ed2939"/>',
  VN: '<rect width="24" height="16" fill="#da251d"/><polygon points="12,3.8 13.1,7.1 16.6,7.1 13.8,9.1 14.9,12.4 12,10.3 9.1,12.4 10.2,9.1 7.4,7.1 10.9,7.1" fill="#ff0"/>',
  TH: '<rect width="24" height="16" fill="#a51931"/><rect y="2.6" width="24" height="10.8" fill="#fff"/><rect y="5.2" width="24" height="5.6" fill="#2d2a4a"/>',
  ID: '<rect width="24" height="8" fill="#ce1126"/><rect y="8" width="24" height="8" fill="#fff"/>',
  MY: '<rect width="24" height="16" fill="#fff"/><path d="M0 1.2h24M0 4.4h24M0 7.6h24M0 10.8h24M0 14h24" stroke="#cc0001" stroke-width="1.6"/><rect width="12" height="9" fill="#010066"/><circle cx="5.2" cy="4.5" r="2.5" fill="#fc0"/><circle cx="6.1" cy="4.5" r="2.1" fill="#010066"/>',
  PH: '<rect width="24" height="8" fill="#0038a8"/><rect y="8" width="24" height="8" fill="#ce1126"/><polygon points="0,0 10,8 0,16" fill="#fff"/><circle cx="3.6" cy="8" r="1.6" fill="#fcd116"/>',
  TR: '<rect width="24" height="16" fill="#e30a17"/><circle cx="9.8" cy="8" r="3.6" fill="#fff"/><circle cx="10.9" cy="8" r="2.9" fill="#e30a17"/><circle cx="14.5" cy="8" r="1.1" fill="#fff"/>',
  AE: '<rect width="24" height="5.4" fill="#00732f"/><rect y="5.3" width="24" height="5.4" fill="#fff"/><rect y="10.7" width="24" height="5.3" fill="#111"/><rect width="6" height="16" fill="#f00"/>',
  ZA: '<rect width="24" height="8" fill="#de3831"/><rect y="8" width="24" height="8" fill="#002395"/><path d="M0 0l10 8-10 8" fill="#111" stroke="#ffb612" stroke-width="1.5"/><path d="M0 2l8 6-8 6M8 8h16" fill="none" stroke="#007a4d" stroke-width="2.6"/>',
  MX: '<rect width="8" height="16" fill="#006847"/><rect x="8" width="8" height="16" fill="#fff"/><rect x="16" width="8" height="16" fill="#ce1126"/><circle cx="12" cy="8" r="1.6" fill="#8c5a2b"/>',
  AR: '<rect width="24" height="5.4" fill="#74acdf"/><rect y="5.3" width="24" height="5.4" fill="#fff"/><rect y="10.7" width="24" height="5.3" fill="#74acdf"/><circle cx="12" cy="8" r="1.6" fill="#f6b40e"/>',
  NZ: '<rect width="24" height="16" fill="#00247d"/><rect width="11" height="8" fill="#012169"/><path d="M5.5 0v8M0 4h11" stroke="#fff" stroke-width="2"/><path d="M5.5 0v8M0 4h11" stroke="#cc142b" stroke-width="1"/><circle cx="17.5" cy="4.5" r="1" fill="#cc142b"/><circle cx="19.5" cy="8" r="1" fill="#cc142b"/><circle cx="17.5" cy="12" r="1.1" fill="#cc142b"/>',
  IL: '<rect width="24" height="16" fill="#fff"/><rect y="2" width="24" height="2" fill="#0038b8"/><rect y="12" width="24" height="2" fill="#0038b8"/><polygon points="12,5.3 14.3,9.6 9.7,9.6" fill="none" stroke="#0038b8" stroke-width=".9"/>',
  SA: '<rect width="24" height="16" fill="#006c35"/><path d="M6 7h12M7 10.5h10" stroke="#fff" stroke-width="1.4" stroke-linecap="round"/>',
  CZ: '<rect width="24" height="8" fill="#fff"/><rect y="8" width="24" height="8" fill="#d7141a"/><polygon points="0,0 11,8 0,16" fill="#11457e"/>',
  PT: '<rect width="9.5" height="16" fill="#006600"/><rect x="9.5" width="14.5" height="16" fill="#ff0000"/><circle cx="9.5" cy="8" r="2.4" fill="#ff0"/>'
};

function geoLookup(ip) {
  if (!ip) return null;
  const key = String(ip).trim();
  return Object.hasOwn(geoMap, key) ? geoMap[key] : null;
}
function geoCountryName(info) {
  if (!info) return '';
  return activeLang === 'en' ? (info.en || info.zh || info.code) : (info.zh || info.en || info.code);
}
function geoLocationText(info) {
  if (!info) return '';
  if (info.special) {
    if (activeLang === 'en') return info.en;
    return info.region || info.zh;
  }
  const parts = [];
  if (info.region) parts.push(info.region);
  if (info.city && info.city.toLowerCase() !== (info.region || '').toLowerCase()) parts.push(info.city);
  return parts.join(' ');
}
function geoFlagHtml(code, special = false) {
  const c = String(code || '').toUpperCase();
  if (!special && Object.hasOwn(GEO_FLAGS, c)) {
    return `<svg class="geo-flag" viewBox="0 0 24 16" aria-hidden="true">${GEO_FLAGS[c]}</svg>`;
  }
  if (special) {
    const cls = c === 'LAN' ? 'geo-sp-lan' : c === 'TUN' ? 'geo-sp-tun' : c === 'CGNAT' ? 'geo-sp-cgnat' : 'geo-sp-other';
    const text = c === 'LOCAL' ? 'LO' : c === 'MULTI' ? 'MC' : c === 'CGNAT' ? 'CG' : c.slice(0, 3);
    return `<b class="geo-code-mark ${cls}" aria-hidden="true">${esc(text)}</b>`;
  }
  if (c && c.length === 2) {
    return `<b class="geo-code-mark geo-iso-mark" aria-hidden="true">${esc(c)}</b>`;
  }
  return `<b class="mark host-mark">IP</b>`;
}
function geoTagHtml(info, compact = false) {
  if (!info) return '';
  const name = geoCountryName(info);
  const cls = info.special
    ? (info.code === 'TUN' ? 'geo-tag geo-tag-tun' : info.code === 'LAN' ? 'geo-tag geo-tag-lan' : 'geo-tag geo-tag-sp')
    : 'geo-tag';
  const loc = geoLocationText(info);
  const title = [name, loc, info.isp].filter(Boolean).join(' · ');
  return `<span class="${cls}${compact ? ' compact' : ''}" title="${esc(title)}">${esc(name)}</span>`;
}
function geoMatchesTerm(ip, term) {
  if (!term) return true;
  const info = geoLookup(ip);
  if (!info) return false;
  return [info.code, info.zh, info.en, info.region, info.city, info.isp]
    .some(s => s && String(s).toLowerCase().includes(term));
}
function mergeGeo(delta) {
  if (!delta || typeof delta !== 'object') return false;
  let changed = false;
  for (const [ip, info] of Object.entries(delta)) {
    if (info && typeof info === 'object' && info.code) {
      geoMap[ip] = info;
      changed = true;
    }
  }
  return changed;
}
function requestMissingGeo(ips) {
  if (!window.ipc || !ips?.length) return;
  const missing = [];
  const seen = new Set();
  for (const raw of ips) {
    const ip = String(raw || '').trim();
    if (!ip || seen.has(ip) || Object.hasOwn(geoMap, ip)) continue;
    seen.add(ip);
    missing.push(ip);
    if (missing.length >= 200) break;
  }
  if (missing.length) post('geoip:lookup:' + JSON.stringify(missing));
}

window.geoUpdate = delta => {
  if (!mergeGeo(delta)) return;
  if (typeof view !== 'undefined') {
    if (view === 'apps' && typeof browse === 'function' && data) browse();
    if (view === 'map') renderMap();
    if (view === 'usage' && typeof report !== 'undefined' && report && typeof displayedQuery !== 'undefined' && displayedQuery?.kind === 'hosts') {
      renderUsage(report, displayedQuery);
    }
    if (activeHostDetailIp && $('detail')?.open && typeof showHost === 'function') {
      showHost(activeHostDetailIp);
    }
  }
};
window.geoStatus = st => {
  if (!st || typeof st !== 'object') return;
  geoStatusInfo = st;
  renderGeoSettings();
  if (view === 'map') renderMap();
};

// ---------------- Settings → GeoIP Section ----------------
function renderGeoSettings() {
  if (!$('geoCard')) return;
  const st = geoStatusInfo;
  const badge = $('geoBadge');
  badge.hidden = false;
  if (st.downloading) {
    badge.className = 'pill accent-pill';
    badge.textContent = t('geo_badge_dl');
  } else if (st.mode === 'mmdb') {
    badge.className = 'pill good-pill';
    badge.textContent = t('geo_badge_mmdb');
  } else if (st.mode === 'online') {
    badge.className = 'pill accent-pill';
    badge.textContent = t('geo_badge_online');
  } else {
    badge.className = 'pill';
    badge.textContent = t('geo_badge_local');
  }

  if ($('geoOnline')) $('geoOnline').checked = Boolean(st.online_enabled);

  let summary = '';
  if (st.mode === 'mmdb') {
    const built = st.db_built_at ? ' · ' + dayAt(st.db_built_at) : '';
    summary = t('geo_sum_mmdb', st.db_name || 'MMDB', st.db_type || 'MMDB', format(st.db_size)) + built;
  } else if (st.mode === 'online') {
    summary = t('geo_sum_online', st.cache_count || 0);
  } else {
    summary = t('geo_sum_local');
  }
  $('geoSummary').textContent = summary;
  $('geoDbPath').textContent = st.db_path ? st.db_path : '';
  $('geoDbPath').hidden = !st.db_path;

  const prog = $('geoProgress');
  if (st.downloading) {
    prog.hidden = false;
    const known = st.total > 0;
    const pct = known ? Math.min(100, Math.round(st.downloaded * 100 / st.total)) : 0;
    $('geoBar').classList.toggle('indeterminate', !known);
    $('geoBarFill').style.width = known ? pct + '%' : '';
    $('geoProgressBytes').textContent = known
      ? `${format(st.downloaded)} / ${format(st.total)} (${pct}%)`
      : format(st.downloaded);
    $('geoProgressRate').textContent = st.speed_bps ? format(st.speed_bps, true) : '';
  } else {
    prog.hidden = true;
  }

  warning($('geoError'), st.error || '');
  const busy = Boolean(st.downloading);
  const smokeMode = data?.mode === 'smoke';
  if ($('geoDlCity')) $('geoDlCity').disabled = busy || smokeMode;
  if ($('geoDlCountry')) $('geoDlCountry').disabled = busy || smokeMode;
  if ($('geoPickDb')) $('geoPickDb').disabled = busy || smokeMode;
  if ($('geoCancelDl')) $('geoCancelDl').hidden = !busy;
  if ($('geoClearDb')) $('geoClearDb').hidden = !st.db_path || busy;
  if ($('geoClearCache')) $('geoClearCache').disabled = busy || smokeMode || !(st.cache_count > 0);
}

// ---------------- World Map View ----------------
const MAP_LON_MIN = -180, MAP_LON_MAX = 180;
const MAP_LAT_MIN = -58, MAP_LAT_MAX = 84;
const MAP_COUNTRY_INDEX = new Map();
if (typeof WORLD_MAP !== 'undefined') {
  for (const [code, rings] of WORLD_MAP) {
    MAP_COUNTRY_INDEX.set(code, rings);
  }
}

function mapMetricValue(entry) {
  if (mapMetric === 'rx') return entry.rx;
  if (mapMetric === 'tx') return entry.tx;
  if (mapMetric === 'ips') return entry.ips.length;
  if (mapMetric === 'speed') return entry.rateRx + entry.rateTx;
  return entry.rx + entry.tx;
}

function getMapHostRows() {
  if (mapPeriod === 'live') {
    return (data?.hosts || []).map(h => ({
      ip: h.ip,
      rx: h.session?.rx || 0,
      tx: h.session?.tx || 0,
      rateRx: h.rate?.rx || 0,
      rateTx: h.rate?.tx || 0,
      count: h.count || 0,
      apps: h.apps || []
    }));
  }
  const rows = mapHistory?.result?.hosts || [];
  return rows.map(r => ({
    ip: r.name,
    rx: r.rx || 0,
    tx: r.tx || 0,
    rateRx: 0,
    rateTx: 0,
    count: 0,
    apps: []
  }));
}

function aggregateMapData() {
  const rows = getMapHostRows();
  const byCountry = new Map();
  const specialGroups = new Map();
  const nodes = new Map();
  let publicTotal = 0, publicResolved = 0, specialCount = 0;

  for (const row of rows) {
    const info = geoLookup(row.ip);
    if (info?.special) {
      specialCount++;
      let sp = specialGroups.get(info.code);
      if (!sp) {
        sp = { code: info.code, info, ips: [], rx: 0, tx: 0, rateRx: 0, rateTx: 0 };
        specialGroups.set(info.code, sp);
      }
      sp.ips.push(row);
      sp.rx += row.rx; sp.tx += row.tx;
      sp.rateRx += row.rateRx; sp.rateTx += row.rateTx;
      continue;
    }
    publicTotal++;
    if (!info) continue;
    publicResolved++;
    let c = byCountry.get(info.code);
    if (!c) {
      c = {
        code: info.code, info, ips: [], rx: 0, tx: 0, rateRx: 0, rateTx: 0,
        conns: 0, cities: new Map(), apps: new Map(), latSum: 0, lonSum: 0, coordN: 0
      };
      byCountry.set(info.code, c);
    }
    c.ips.push({ ...row, geo: info });
    c.rx += row.rx; c.tx += row.tx;
    c.rateRx += row.rateRx; c.rateTx += row.rateTx;
    c.conns += row.count;
    const loc = geoLocationText(info);
    if (loc) c.cities.set(loc, (c.cities.get(loc) || 0) + row.rx + row.tx + 1);
    for (const a of row.apps) c.apps.set(a, (c.apps.get(a) || 0) + 1);
    if (Number.isFinite(info.lat) && Number.isFinite(info.lon)) {
      c.latSum += info.lat; c.lonSum += info.lon; c.coordN++;
      const nk = info.code + ':' + Math.round(info.lat * 2) + ',' + Math.round(info.lon * 2);
      let n = nodes.get(nk);
      if (!n) {
        n = {
          code: info.code, info, label: loc || geoCountryName(info),
          lat: info.lat, lon: info.lon, ips: [], rx: 0, tx: 0, rateRx: 0, rateTx: 0, apps: new Set()
        };
        nodes.set(nk, n);
      }
      n.ips.push(row.ip);
      n.rx += row.rx; n.tx += row.tx;
      n.rateRx += row.rateRx; n.rateTx += row.rateTx;
      for (const a of row.apps) if (n.apps.size < 5) n.apps.add(a);
    }
  }

  const countries = [...byCountry.values()];
  for (const c of countries) {
    c.ips.sort((a, b) => (b.rx + b.tx) - (a.rx + a.tx));
    c.topCities = [...c.cities.entries()].sort((a, b) => b[1] - a[1]).slice(0, 3).map(x => x[0]);
    c.topApps = [...c.apps.entries()].sort((a, b) => b[1] - a[1]).slice(0, 3).map(x => x[0]);
    c.lat = c.coordN ? c.latSum / c.coordN : null;
    c.lon = c.coordN ? c.lonSum / c.coordN : null;
  }
  countries.sort((a, b) => mapMetricValue(b) - mapMetricValue(a) || b.ips.length - a.ips.length || a.code.localeCompare(b.code));
  const nodeList = [...nodes.values()].sort((a, b) => mapMetricValue(b) - mapMetricValue(a));
  const specials = [...specialGroups.values()].sort((a, b) => (b.rx + b.tx) - (a.rx + a.tx));

  // Estimate local origin for traffic arcs (prefer user's largest CN node, else Beijing/Shanghai centroid).
  let origin = { lat: 35.86, lon: 104.20 };
  const cnNode = nodeList.find(n => n.code === 'CN');
  if (cnNode) origin = { lat: cnNode.lat, lon: cnNode.lon };
  else if (nodeList.length) origin = { lat: nodeList[0].lat, lon: nodeList[0].lon };

  return {
    byCountry, countries, nodes: nodeList, specials, origin,
    publicTotal, publicResolved, specialCount,
    totalMetric: countries.reduce((s, c) => s + mapMetricValue(c), 0)
  };
}

function loadMapHistory(quiet = false) {
  if (mapPeriod === 'live' || !connected || !data) return;
  const span = Number(mapPeriod);
  const q = { ...calendar(span), kind: 'hosts', adapter: '', offset: 0, filter: '' };
  sendQuery(q, quiet, 'map');
}

function projectPoint(lon, lat, w, h) {
  const baseX = (lon - MAP_LON_MIN) / (MAP_LON_MAX - MAP_LON_MIN) * w;
  const baseY = (MAP_LAT_MAX - lat) / (MAP_LAT_MAX - MAP_LAT_MIN) * h;
  return [
    baseX * mapTransform.scale + mapTransform.tx,
    baseY * mapTransform.scale + mapTransform.ty
  ];
}

function unprojectPoint(px, py, w, h) {
  const baseX = (px - mapTransform.tx) / mapTransform.scale;
  const baseY = (py - mapTransform.ty) / mapTransform.scale;
  const lon = MAP_LON_MIN + (baseX / w) * (MAP_LON_MAX - MAP_LON_MIN);
  const lat = MAP_LAT_MAX - (baseY / h) * (MAP_LAT_MAX - MAP_LAT_MIN);
  return [lon, lat];
}

function clampMapTransform(w, h) {
  mapTransform.scale = Math.max(1, Math.min(8, mapTransform.scale));
  const maxTx = 0, minTx = w * (1 - mapTransform.scale);
  const maxTy = 0, minTy = h * (1 - mapTransform.scale);
  mapTransform.tx = Math.max(minTx, Math.min(maxTx, mapTransform.tx));
  mapTransform.ty = Math.max(minTy, Math.min(maxTy, mapTransform.ty));
}

function pointInRing(lon5, lat5, ring) {
  let inside = false;
  for (let i = 0, j = ring.length - 2; i < ring.length; j = i, i += 2) {
    const xi = ring[i], yi = ring[i + 1];
    const xj = ring[j], yj = ring[j + 1];
    const intersect = ((yi > lat5) !== (yj > lat5)) &&
      (lon5 < (xj - xi) * (lat5 - yi) / ((yj - yi) || 1e-9) + xi);
    if (intersect) inside = !inside;
  }
  return inside;
}

function hitTestCountry(lon, lat) {
  if (typeof WORLD_MAP === 'undefined') return '';
  const lon5 = lon * 5, lat5 = lat * 5;
  for (const [code, rings] of WORLD_MAP) {
    for (const ring of rings) {
      if (pointInRing(lon5, lat5, ring)) return code;
    }
  }
  return '';
}

function drawWorldMap() {
  const wrap = $('worldMapWrap');
  if (!wrap) return;
  const canvas = wrap.querySelector('canvas');
  const dpr = Math.min(devicePixelRatio || 1, 2);
  const w = Math.max(320, wrap.clientWidth);
  const h = Math.max(240, wrap.clientHeight);
  if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
  }
  clampMapTransform(w, h);
  const c = canvas.getContext('2d');
  c.setTransform(dpr, 0, 0, dpr, 0, 0);

  const dark = document.documentElement.classList.contains('dark');
  const agg = mapLastAgg || aggregateMapData();
  mapLastAgg = agg;

  // Ocean background
  c.fillStyle = dark ? '#181a20' : '#eaf0f7';
  c.fillRect(0, 0, w, h);

  // Subtle graticule grid
  c.save();
  c.strokeStyle = dark ? 'rgba(255,255,255,0.045)' : 'rgba(15,35,65,0.06)';
  c.lineWidth = 1;
  for (let lon = -150; lon <= 150; lon += 30) {
    const [x] = projectPoint(lon, 0, w, h);
    c.beginPath(); c.moveTo(x, 0); c.lineTo(x, h); c.stroke();
  }
  for (let lat = -30; lat <= 60; lat += 30) {
    const [, y] = projectPoint(0, lat, w, h);
    c.strokeStyle = lat === 0
      ? (dark ? 'rgba(76,194,255,0.12)' : 'rgba(0,103,192,0.13)')
      : (dark ? 'rgba(255,255,255,0.045)' : 'rgba(15,35,65,0.06)');
    c.beginPath(); c.moveTo(0, y); c.lineTo(w, y); c.stroke();
  }
  c.restore();

  // Compute log intensity per country
  const maxVal = Math.max(1, ...agg.countries.map(mapMetricValue));
  const maxLog = Math.log10(maxVal + 1);
  const intensityFor = code => {
    const entry = agg.byCountry.get(code);
    if (!entry) return 0;
    const val = mapMetricValue(entry);
    if (val <= 0) return 0.14;
    return 0.22 + 0.78 * (Math.log10(val + 1) / (maxLog || 1));
  };
  const landColor = tVal => {
    if (tVal <= 0) return dark ? '#2a2d36' : '#dce2ec';
    if (dark) {
      // Smooth deep slate-blue -> vibrant cyan
      const r = Math.round(20 + tVal * 32);
      const g = Math.round(78 + tVal * 116);
      const b = Math.round(135 + tVal * 110);
      return `rgb(${r},${g},${b})`;
    }
    const r = Math.round(176 - tVal * 162);
    const g = Math.round(212 - tVal * 95);
    const b = Math.round(244 - tVal * 46);
    return `rgb(${r},${g},${b})`;
  };

  // Draw country polygons
  const borderColor = dark ? 'rgba(255,255,255,0.10)' : 'rgba(255,255,255,0.85)';
  const activeBorder = dark ? 'rgba(130,220,255,0.35)' : 'rgba(0,75,150,0.35)';
  if (typeof WORLD_MAP !== 'undefined') {
    for (const [code, rings] of WORLD_MAP) {
      const inten = intensityFor(code);
      const selected = code === mapSelectedCode;
      const hovered = mapHover?.code === code;
      c.beginPath();
      for (const ring of rings) {
        for (let i = 0; i < ring.length; i += 2) {
          const [x, y] = projectPoint(ring[i] / 5, ring[i + 1] / 5, w, h);
          if (i === 0) c.moveTo(x, y);
          else c.lineTo(x, y);
        }
        c.closePath();
      }
      c.fillStyle = selected
        ? (dark ? '#4cc2ff' : '#0067c0')
        : hovered && inten > 0
          ? (dark ? '#5bd0ff' : '#0b78d0')
          : landColor(inten);
      c.fill();
      c.strokeStyle = selected || hovered
        ? (dark ? '#ffffff' : '#003a70')
        : (inten > 0 ? activeBorder : borderColor);
      c.lineWidth = selected || hovered ? 1.4 : 0.75;
      c.stroke();
    }
  }

  // Draw curved traffic arcs from origin to remote nodes
  const [ox, oy] = projectPoint(agg.origin.lon, agg.origin.lat, w, h);
  if (mapShowArcs && agg.nodes.length > 0) {
    c.save();
    for (const node of agg.nodes.slice(0, 36)) {
      const [nx, ny] = projectPoint(node.lon, node.lat, w, h);
      const dist = Math.hypot(nx - ox, ny - oy);
      if (dist < 14) continue;
      const mx = (ox + nx) / 2;
      const my = (oy + ny) / 2 - Math.min(dist * 0.24, 95);
      const liveSpeed = node.rateRx + node.rateTx;
      const weight = Math.log10(mapMetricValue(node) + 1) / (maxLog || 1);
      const highlighted = mapSelectedCode && node.code === mapSelectedCode;
      const dimmed = mapSelectedCode && node.code !== mapSelectedCode;
      const alpha = dimmed ? 0.08 : highlighted ? 0.85 : (0.18 + weight * 0.42);
      c.strokeStyle = liveSpeed > 0
        ? (dark ? `rgba(255,148,104,${Math.min(0.9, alpha + 0.2)})` : `rgba(207,79,38,${Math.min(0.88, alpha + 0.2)})`)
        : (dark ? `rgba(76,194,255,${alpha})` : `rgba(0,103,192,${alpha})`);
      c.lineWidth = highlighted ? 2.1 : (0.85 + weight * 1.3);
      c.beginPath();
      c.moveTo(ox, oy);
      c.quadraticCurveTo(mx, my, nx, ny);
      c.stroke();
    }
    c.restore();
  }

  // Draw city / coordinate nodes
  for (const node of agg.nodes) {
    const [nx, ny] = projectPoint(node.lon, node.lat, w, h);
    const val = mapMetricValue(node);
    const weight = Math.log10(val + 1) / (maxLog || 1);
    const r = 3.2 + weight * 5.2;
    const isSel = mapSelectedCode && node.code === mapSelectedCode;
    const dimmed = mapSelectedCode && node.code !== mapSelectedCode;
    const liveActive = (node.rateRx + node.rateTx) > 0;
    const coreColor = liveActive
      ? (dark ? '#ff9d76' : '#d94d20')
      : (dark ? '#7ee4ff' : '#0067c0');
    const haloColor = liveActive
      ? (dark ? 'rgba(255,139,102,0.28)' : 'rgba(207,79,38,0.22)')
      : (dark ? 'rgba(76,194,255,0.28)' : 'rgba(0,103,192,0.22)');

    c.save();
    c.globalAlpha = dimmed ? 0.25 : 1;
    c.beginPath();
    c.arc(nx, ny, r * (isSel ? 2.4 : 1.9), 0, Math.PI * 2);
    c.fillStyle = haloColor;
    c.fill();

    c.beginPath();
    c.arc(nx, ny, r, 0, Math.PI * 2);
    c.fillStyle = coreColor;
    c.fill();
    c.strokeStyle = dark ? '#181a20' : '#ffffff';
    c.lineWidth = 1.1;
    c.stroke();
    c.restore();
  }

  // Render hover tooltip
  const tip = $('mapTip');
  if (tip) {
    if (!mapHover) {
      tip.hidden = true;
    } else {
      const entry = agg.byCountry.get(mapHover.code);
      const node = mapHover.node;
      if (node) {
        const title = `${geoCountryName(node.info)}${node.label && node.label !== geoCountryName(node.info) ? ' · ' + node.label : ''}`;
        tip.innerHTML = `<div class="map-tip-head">${geoFlagHtml(node.code)}<strong>${esc(title)}</strong></div>
          <div><span>${t('map_tip_ips')}</span><b class="mono">${node.ips.length}</b></div>
          <div><b class="dot blue"></b><span>${t('col_rx')}</span><b class="mono">${format(node.rx)}</b></div>
          <div><b class="dot orange"></b><span>${t('col_tx')}</span><b class="mono">${format(node.tx)}</b></div>`
          + (mapPeriod === 'live' && (node.rateRx + node.rateTx) > 0
            ? `<div><span>${t('map_tip_live')}</span><b class="mono">↓ ${format(node.rateRx, true)} · ↑ ${format(node.rateTx, true)}</b></div>`
            : '')
          + (node.apps.size ? `<div class="map-tip-sub">${esc([...node.apps].slice(0, 3).join('、'))}</div>` : '');
        positionMapTip(tip, mapHover.x, mapHover.y, w, h);
      } else if (entry) {
        tip.innerHTML = `<div class="map-tip-head">${geoFlagHtml(entry.code)}<strong>${esc(geoCountryName(entry.info))} (${esc(entry.code)})</strong></div>
          <div><span>${t('map_tip_ips')}</span><b class="mono">${entry.ips.length}</b></div>
          <div><b class="dot blue"></b><span>${t('col_rx')}</span><b class="mono">${format(entry.rx)}</b></div>
          <div><b class="dot orange"></b><span>${t('col_tx')}</span><b class="mono">${format(entry.tx)}</b></div>`
          + (entry.topCities.length ? `<div class="map-tip-sub">${esc(entry.topCities.join(' · '))}</div>` : '')
          + (entry.topApps.length ? `<div class="map-tip-sub">${esc(entry.topApps.join('、'))}</div>` : '');
        positionMapTip(tip, mapHover.x, mapHover.y, w, h);
      } else {
        tip.hidden = true;
      }
    }
  }
}

function positionMapTip(tip, x, y, w, h) {
  tip.hidden = false;
  const tw = tip.offsetWidth || 180, th = tip.offsetHeight || 100;
  const left = Math.min(w - tw - 10, Math.max(10, x + 14));
  const top = Math.min(h - th - 10, Math.max(10, y - th / 2));
  tip.style.left = left + 'px';
  tip.style.top = top + 'px';
}

function renderMap() {
  if (!$('map')) return;
  const agg = aggregateMapData();
  mapLastAgg = agg;

  if (mapSelectedCode && !agg.byCountry.has(mapSelectedCode)) {
    mapSelectedCode = '';
  }

  // Vitals strip
  $('mapVitalCountries').textContent = String(agg.countries.length);
  $('mapVitalIps').textContent = `${agg.publicResolved} / ${agg.publicTotal}`;
  const top = agg.countries[0];
  if (top) {
    const share = agg.totalMetric > 0 ? ((mapMetricValue(top) / agg.totalMetric) * 100).toFixed(1) + '%' : '';
    $('mapVitalTop').innerHTML = `${geoFlagHtml(top.code)}<span>${esc(geoCountryName(top.info))}</span>`;
    $('mapVitalTopSub').textContent = `${top.ips.length} IP · ${format(top.rx + top.tx)}${share ? ' (' + share + ')' : ''}`;
  } else {
    $('mapVitalTop').textContent = '—';
    $('mapVitalTopSub').textContent = t('map_no_public');
  }
  $('mapVitalSpecial').textContent = String(agg.specialCount);
  $('mapVitalSpecialSub').textContent = agg.specials.length
    ? agg.specials.map(s => `${geoCountryName(s.info)} ${s.ips.length}`).join(' · ')
    : t('map_special_sub');

  // Hint banner when public IPs are unresolved & offline
  const unresolved = agg.publicTotal - agg.publicResolved;
  if ($('mapGeoHint')) {
    if (unresolved > 0 && geoStatusInfo.mode === 'local') {
      $('mapGeoHint').hidden = false;
      $('mapGeoHintText').textContent = t('map_hint_offline', unresolved);
    } else if (unresolved > 0 && geoStatusInfo.mode === 'online') {
      $('mapGeoHint').hidden = false;
      $('mapGeoHintText').textContent = t('map_hint_resolving', unresolved);
    } else {
      $('mapGeoHint').hidden = true;
    }
  }

  // Metric live speed option disabled for history mode
  const speedOpt = $('mapMetric')?.querySelector('[value="speed"]');
  if (speedOpt) speedOpt.disabled = mapPeriod !== 'live';
  if (mapPeriod !== 'live' && mapMetric === 'speed') {
    mapMetric = 'total';
    if ($('mapMetric')) $('mapMetric').value = 'total';
  }

  // Side panel: country ranking OR selected country drill-down
  const panel = $('mapRankList');
  const titleEl = $('mapSideTitle');
  const backBtn = $('mapSideBack');
  if (mapSelectedCode && agg.byCountry.has(mapSelectedCode)) {
    const entry = agg.byCountry.get(mapSelectedCode);
    titleEl.innerHTML = `${geoFlagHtml(entry.code)}<span>${esc(geoCountryName(entry.info))} (${entry.ips.length})</span>`;
    backBtn.hidden = false;
    ink(panel, entry.ips.map(h => {
      const loc = geoLocationText(h.geo);
      const sub = [loc, h.geo?.isp, h.apps?.length ? h.apps.join('、') : ''].filter(Boolean).join(' · ');
      return `<button class="map-ip-row" data-map-ip="${esc(h.ip)}">
        <div class="map-ip-main"><strong class="mono">${esc(h.ip)}</strong><span class="mono">${format(h.rx + h.tx)}</span></div>
        <div class="map-ip-sub"><span title="${esc(sub)}">${esc(sub || '—')}</span><span class="mono"><b class="rx">↓${format(h.rx)}</b> <b class="tx">↑${format(h.tx)}</b></span></div>
      </button>`;
    }).join(''));
  } else {
    titleEl.textContent = t('map_rank_title');
    backBtn.hidden = true;
    if (!agg.countries.length) {
      ink(panel, empty(mapPeriod !== 'live' && !mapHistory?.result ? t('chart_loading') : t('map_empty')));
    } else {
      const maxM = Math.max(1, mapMetricValue(agg.countries[0]));
      ink(panel, agg.countries.map(c => {
        const val = mapMetricValue(c);
        const pct = Math.max(3, Math.round((val / maxM) * 100));
        const share = agg.totalMetric > 0 ? (val * 100 / agg.totalMetric).toFixed(1) + '%' : '';
        const rightText = mapMetric === 'ips'
          ? `${c.ips.length} IP`
          : mapMetric === 'speed'
            ? format(c.rateRx + c.rateTx, true)
            : format(val);
        return `<button class="map-country-row" data-map-country="${esc(c.code)}">
          <div class="map-c-top">
            <span class="map-c-name">${geoFlagHtml(c.code)}<strong>${esc(geoCountryName(c.info))}</strong><small class="muted">${c.ips.length} IP</small></span>
            <span class="mono">${esc(rightText)}</span>
          </div>
          <div class="map-c-bar"><b style="width:${pct}%"></b></div>
          <div class="map-c-meta">
            <span title="${esc(c.topCities.join(' · '))}">${esc(c.topCities.join(' · ') || c.code)}</span>
            <span class="mono">${esc(share)}</span>
          </div>
        </button>`;
      }).join(''));
    }
  }

  // Special / Local IPs footer strip
  const spStrip = $('mapSpecialStrip');
  if (spStrip) {
    if (!agg.specials.length) {
      spStrip.hidden = true;
    } else {
      spStrip.hidden = false;
      ink(spStrip, `<span class="muted">${esc(t('map_local_label'))}</span>` + agg.specials.map(s =>
        `<button class="map-sp-chip" data-map-special="${esc(geoCountryName(s.info))}">${geoFlagHtml(s.code, true)}<span>${esc(geoCountryName(s.info))}</span><b class="mono">${s.ips.length}</b></button>`
      ).join(''));
    }
  }

  drawWorldMap();
}

function focusCountryOnMap(code) {
  mapSelectedCode = code || '';
  if (view !== 'map') go('map');
  else renderMap();
}

// Bind map interactions
(function initMapControls() {
  const wrap = $('worldMapWrap');
  if (!wrap) return;
  const canvas = wrap.querySelector('canvas');

  const hitTestAt = (x, y) => {
    const w = wrap.clientWidth, h = wrap.clientHeight;
    const agg = mapLastAgg;
    if (agg) {
      let bestNode = null, bestDist = 13;
      for (const node of agg.nodes) {
        const [nx, ny] = projectPoint(node.lon, node.lat, w, h);
        const d = Math.hypot(nx - x, ny - y);
        if (d < bestDist) {
          bestDist = d;
          bestNode = node;
        }
      }
      if (bestNode) return { kind: 'node', code: bestNode.code, node: bestNode, x, y };
    }
    const [lon, lat] = unprojectPoint(x, y, w, h);
    const code = hitTestCountry(lon, lat);
    if (code && agg?.byCountry.has(code)) {
      return { kind: 'country', code, node: null, x, y };
    }
    return null;
  };

  canvas.addEventListener('mousedown', e => {
    if (e.button !== 0) return;
    mapDragging = { x: e.clientX, y: e.clientY, tx: mapTransform.tx, ty: mapTransform.ty, moved: false };
    wrap.classList.add('dragging');
  });
  window.addEventListener('mousemove', e => {
    if (!mapDragging) return;
    const dx = e.clientX - mapDragging.x, dy = e.clientY - mapDragging.y;
    if (Math.hypot(dx, dy) > 4) mapDragging.moved = true;
    mapTransform.tx = mapDragging.tx + dx;
    mapTransform.ty = mapDragging.ty + dy;
    drawWorldMap();
  });
  window.addEventListener('mouseup', () => {
    if (!mapDragging) return;
    mapDragging = null;
    wrap.classList.remove('dragging');
  });
  canvas.addEventListener('mousemove', e => {
    if (mapDragging) return;
    const rect = canvas.getBoundingClientRect();
    const x = e.clientX - rect.left, y = e.clientY - rect.top;
    const hit = hitTestAt(x, y);
    const changed = (hit?.code !== mapHover?.code) || (hit?.node !== mapHover?.node) || Boolean(hit);
    mapHover = hit;
    canvas.style.cursor = hit ? 'pointer' : (mapTransform.scale > 1 ? 'grab' : 'default');
    if (changed) drawWorldMap();
  });
  canvas.addEventListener('mouseleave', () => {
    if (mapHover) { mapHover = null; drawWorldMap(); }
  });
  canvas.addEventListener('click', e => {
    const rect = canvas.getBoundingClientRect();
    const hit = hitTestAt(e.clientX - rect.left, e.clientY - rect.top);
    if (hit?.code) {
      mapSelectedCode = mapSelectedCode === hit.code ? '' : hit.code;
      renderMap();
    } else if (mapSelectedCode) {
      mapSelectedCode = '';
      renderMap();
    }
  });
  canvas.addEventListener('wheel', e => {
    e.preventDefault();
    const rect = canvas.getBoundingClientRect();
    const mx = e.clientX - rect.left, my = e.clientY - rect.top;
    const factor = e.deltaY < 0 ? 1.25 : 0.8;
    const oldScale = mapTransform.scale;
    const newScale = Math.max(1, Math.min(8, oldScale * factor));
    const ratio = newScale / oldScale;
    mapTransform.tx = mx - (mx - mapTransform.tx) * ratio;
    mapTransform.ty = my - (my - mapTransform.ty) * ratio;
    mapTransform.scale = newScale;
    drawWorldMap();
  }, { passive: false });

  const zoomBy = factor => {
    const w = wrap.clientWidth, h = wrap.clientHeight;
    const cx = w / 2, cy = h / 2;
    const oldScale = mapTransform.scale;
    const newScale = Math.max(1, Math.min(8, oldScale * factor));
    const ratio = newScale / oldScale;
    mapTransform.tx = cx - (cx - mapTransform.tx) * ratio;
    mapTransform.ty = cy - (cy - mapTransform.ty) * ratio;
    mapTransform.scale = newScale;
    drawWorldMap();
  };
  if ($('mapZoomIn')) $('mapZoomIn').onclick = () => zoomBy(1.4);
  if ($('mapZoomOut')) $('mapZoomOut').onclick = () => zoomBy(1 / 1.4);
  if ($('mapZoomReset')) $('mapZoomReset').onclick = () => {
    mapTransform = { scale: 1, tx: 0, ty: 0 };
    drawWorldMap();
  };
  if ($('mapArcsToggle')) $('mapArcsToggle').onclick = () => {
    mapShowArcs = !mapShowArcs;
    $('mapArcsToggle').setAttribute('aria-pressed', String(mapShowArcs));
    drawWorldMap();
  };
  if ($('mapMetric')) $('mapMetric').onchange = () => {
    mapMetric = $('mapMetric').value;
    renderMap();
  };
  all('[data-map-period]').forEach(btn => btn.onclick = () => {
    mapPeriod = btn.dataset.mapPeriod;
    pick('mapPeriod', btn);
    mapSelectedCode = '';
    if (mapPeriod === 'live') {
      renderMap();
    } else {
      mapHistory = null;
      loadMapHistory();
      renderMap();
    }
  });
  if ($('mapSideBack')) $('mapSideBack').onclick = () => {
    mapSelectedCode = '';
    renderMap();
  };
  if ($('mapRankList')) $('mapRankList').onclick = e => {
    const cBtn = e.target.closest('[data-map-country]');
    if (cBtn) {
      mapSelectedCode = cBtn.dataset.mapCountry;
      renderMap();
      return;
    }
    const ipBtn = e.target.closest('[data-map-ip]');
    if (ipBtn) {
      const ip = ipBtn.dataset.mapIp;
      if (mapPeriod === 'live' && (data?.hosts || []).some(h => h.ip === ip)) {
        showHost(ip);
      } else {
        $('source').value = 'current';
        $('histAdapter').value = '';
        setUsageKind('hosts', false);
        $('appSearch').value = ip;
        setDays(document.querySelector(`[data-days="${mapPeriod === 'live' ? '30' : mapPeriod}"]`) || document.querySelector('[data-days="30"]'));
        go('usage');
      }
    }
  };
  if ($('mapSpecialStrip')) $('mapSpecialStrip').onclick = e => {
    const chip = e.target.closest('[data-map-special]');
    if (!chip) return;
    $('search').value = chip.dataset.mapSpecial;
    setMode('hosts');
    go('apps');
  };
  if ($('mapOpenGeoPrefs')) $('mapOpenGeoPrefs').onclick = () => {
    go('prefs');
    const btn = document.querySelector('[data-pref-sec="sec-geoip"]');
    if (btn) all('[data-pref-sec]').forEach(b => b.setAttribute('aria-current', String(b === btn)));
    $('sec-geoip')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  };

  // Settings → GeoIP buttons
  if ($('geoOnline')) $('geoOnline').onchange = () => post('geoip:online:' + String($('geoOnline').checked));
  if ($('geoDlCity')) $('geoDlCity').onclick = () => post('geoip:download:city');
  if ($('geoDlCountry')) $('geoDlCountry').onclick = () => post('geoip:download:country');
  if ($('geoPickDb')) $('geoPickDb').onclick = () => post('geoip:pick');
  if ($('geoCancelDl')) $('geoCancelDl').onclick = () => post('geoip:cancel');
  if ($('geoClearDb')) $('geoClearDb').onclick = () => post('geoip:clear-db');
  if ($('geoClearCache')) $('geoClearCache').onclick = () => post('geoip:clear-cache');

  if (typeof ResizeObserver === 'function') {
    new ResizeObserver(() => {
      if (view === 'map') drawWorldMap();
    }).observe(wrap);
  }
})();
