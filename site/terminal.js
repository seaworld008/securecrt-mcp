"use strict";

// The illustration is generated once, without a client-side renderer. The
// keyboard and casing share one projection, with vertical key travel.
function keyboard() {
  const rows = [
    [1,1,1,1,1,1,1,1,1,1,1,1,1,2],
    [1.5,1,1,1,1,1,1,1,1,1,1,1,1,1.5],
    [1.8,1,1,1,1,1,1,1,1,1,1,1,2.2],
    [2.3,1,1,1,1,1,1,1,1,1,1,2.7],
    [1.5,1.25,1.25,6.25,1.25,1.25,1.25,1],
  ];
  return rows.map((row, i) => {
    let x = 12;
    return row.map((size, j) => {
      const width = size * 24 - 2, end = j === row.length - 1;
      const color = i === 0 && !j ? "#ff8959" : i === 2 && end ? "#4ae1a1"
        : (size > 1 && size < 4 || i === 4 && j !== 3) ? "#c2c6bb" : "#fff9df";
      const cap = `<g transform="translate(${x} ${14+i*23})" stroke-width="1.6">
        <rect y="3" width="${width}" height="20" rx="3" fill="#80877d"/>
        <path d="M3-4H${width-3}l3 8v15h-${width}V4Z" fill="#b8b7a5"/>
        <rect x="3" y="-5" width="${width-6}" height="17" rx="3" fill="${color}"/>
        ${i<4?`<path d="M7 1h${i===2&&end?17:4}" stroke="#687569" stroke-width="1.8"/>`:""}
      </g>`;
      x += size * 24;
      return cap;
    }).join("");
  }).join("");
}

function repeat(count, draw) {
  return Array.from({length:count}, (_,i) => draw(i)).join("");
}

function terminal() {
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 684 548" fill="none" stroke="#192f2a" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
  <defs>
    <linearGradient id="ivory" x2=".18" y2="1">
      <stop stop-color="#fffeea"/><stop offset=".77" stop-color="#eee9d3"/><stop offset="1" stop-color="#d7d5bc"/>
    </linearGradient>
    <linearGradient id="side" x2="1" y2=".2">
      <stop stop-color="#abb3a3"/><stop offset=".55" stop-color="#bbc1ae"/><stop offset="1" stop-color="#8b9a90"/>
    </linearGradient>
    <linearGradient id="rim" x2=".2" y2="1">
      <stop stop-color="#737d70"/><stop offset=".17" stop-color="#9b9d89"/><stop offset=".8" stop-color="#c8c7a9"/><stop offset="1" stop-color="#fffde4"/>
    </linearGradient>
    <radialGradient id="glass">
      <stop stop-color="#154b39"/><stop offset=".76" stop-color="#0b3129"/><stop offset="1" stop-color="#071e1c"/>
    </radialGradient>
    <radialGradient id="ground">
      <stop stop-color="#203f33" stop-opacity=".26"/><stop offset="1" stop-color="#335343" stop-opacity="0"/>
    </radialGradient>
    <pattern id="scan" width="4" height="4" patternUnits="userSpaceOnUse">
      <path d="M0 2h4" stroke="#061e17" stroke-width="1.2" opacity=".35"/>
    </pattern>
    <pattern id="mesh" width="5" height="5" patternUnits="userSpaceOnUse">
      <circle cx="1" cy="1" r=".8" stroke="none" fill="#0a3328" opacity=".38"/>
    </pattern>
    <pattern id="hatch" width="6" height="6" patternUnits="userSpaceOnUse">
      <path d="M-1 1l2-2m-1 6 6-6m-1 7 2-2" stroke="#1f4035" stroke-width=".7" opacity=".3"/>
    </pattern>
    <filter id="glow" x="-60%" y="-60%" width="220%" height="220%">
      <feGaussianBlur stdDeviation="7"/>
    </filter>
    <path id="crt" d="M47 65Q49 44 72 41Q175 33 283 41Q307 43 310 65Q318 122 310 182Q308 202 284 204Q177 213 73 204Q50 202 47 182Q40 125 47 65Z"/>
    <path id="sign" d="M0 0h22v10h10v10h11v10h11v10h11v20H54v10H43v10H32v10H22v10H0V80h11V70h11V60h11V40H22V30H11V20H0Z M76 81h70v19H76Z"/>
    <path id="spark" d="M0-19Q1-1 17 0Q1 2 0 19Q-2 2-17 0Q-2-2 0-19Z"/>
    <path id="cord" d="M535 237C639 215 673 287 634 334S606 406 628 413C657 424 667 390 634 389C590 386 585 472 497 448"/>
  </defs>
  <ellipse cx="344" cy="423" rx="325" ry="92" fill="url(#ground)" stroke="none"/>
  <path d="M52 417 315 311 626 380 393 535 20 490Z" fill="url(#mesh)" stroke="none" opacity=".45"/>
  <path d="M378 500 591 378 169 358 24 479Z" fill="#153429" stroke="none" opacity=".18"/>
  <use href="#cord" stroke="#122b27" stroke-width="13"/>
  <use href="#cord" stroke="#53695e" stroke-width="7"/>
  <use href="#cord" stroke="#94a398" stroke-width="1.7" transform="translate(0 -2)"/>
  <!-- Rear chassis, case seam and cooling louvers. -->
  <path d="M130 325 485 285 558 319 557 359 455 412 129 370Z" fill="#52675d"/>
  <path d="M459 360 548 316V351L461 396Z" fill="url(#hatch)"/>
  <path d="M123 90 242 32Q254 25 273 28L562 62Q589 65 589 94V310Q589 333 573 340L452 399 297 206Z" fill="url(#side)"/>
  <path d="m477 122 2 243 94-43q9-5 9-21V85Z" fill="url(#hatch)" stroke="none"/>
  <path d="M118 89 242 30Q253 24 270 26L563 60Q574 61 580 68L449 134Z" fill="#fffce3"/>
  <path d="m137 88 113-54 304 33-101 52Z" fill="url(#mesh)" stroke="none" opacity=".35"/>
  <path d="m214 76 41-20 129 14-43 21Z" fill="#d1d3bd" stroke-width="1.6"/>
  ${repeat(13,i=>`<path d="m${222+i*10} ${75+i*1.1} 33-15" stroke-width="3"/>`)}
  <path d="M154 74 480 113Q494 116 494 133V378" stroke-width="2"/>
  <path d="M153 77 476 116Q490 118 490 136V374" stroke="#fffde0" stroke-width="2"/>
  <g transform="matrix(1 -.475 0 1 502 149)" stroke-width="1.7">
    <rect width="68" height="111" rx="6" fill="#99a69a"/>
    ${repeat(11,i=>`<path d="M7 ${8+i*9.4}h54v4H7Z" stroke-width="1.3" fill="#284239"/><path d="M8 ${13+i*9.4}h52" stroke="#e5e8d2" stroke-width="1"/>`)}
    <rect y="157" width="67" height="30" rx="3" fill="#d4d4bc"/>
    ${repeat(15,i=>`<path d="M${6+i*3.8} 164v14" stroke-width="${1+(i%3)}"/>`)}
    <circle cx="59" cy="133" r="4" fill="#d6d7c5"/>
    <path d="m57 132 4 2"/>
  </g>
  <!-- Front panel and phosphor screen. -->
  <g transform="matrix(1 .115 0 1 108 88)">
    <rect x="13" y="229" width="336" height="73" rx="11" fill="#96a396"/>
    <rect x="24" y="290" width="311" height="17" rx="6" fill="#253d35"/>
    <rect x="1" y="7" width="360" height="277" rx="20" fill="#869588"/>
    <rect width="356" height="277" rx="18" fill="url(#ivory)"/>
    <rect x="5" y="5" width="346" height="267" rx="14" stroke="#fffdec" stroke-width="2.2"/>
    <rect x="19" y="18" width="318" height="210" rx="28" fill="url(#rim)" stroke-width="2.2"/>
    <path d="M24 64Q24 26 51 24H297Q321 25 327 40" stroke="#656f60" stroke-width="2"/>
    <path d="M22 194Q24 222 53 222H292Q324 225 330 198" stroke="#fffde7" stroke-width="3"/>
    <path d="M22 53 48 72M22 190l35-17M333 49l-30 17M334 192l-32-20" stroke="#636a5d" stroke-width="1.5"/>
    <use href="#crt" fill="url(#glass)" stroke="#243e36" stroke-width="11"/>
    <use href="#crt" stroke="#041f17" stroke-width="4"/>
    <path d="M68 53Q51 58 53 112L170 45Q102 44 68 53Z" stroke="none" fill="#e4ffe6" opacity=".09"/>
    <path d="M55 177Q58 194 79 194L118 196" stroke="#365f4e" stroke-width="2"/>
    <g fill="#57ff9e" stroke="none">
      <use href="#sign" transform="translate(108 74) scale(.98)" filter="url(#glow)" opacity=".7"/>
      <use href="#sign" transform="translate(108 74) scale(.98)"/>
    </g>
    <use href="#crt" fill="url(#scan)" stroke="none"/>
    <rect x="21" y="239" width="104" height="24" rx="4" fill="#f4f0dd" stroke-width="1.8"/>
    <path d="M29 244h6v14h-6zm10 0h6v14h-6zm10 0h6v14h-6Z" stroke="none" fill="#028e5d"/>
    <text x="65" y="258" fill="#253a31" stroke="none" font-family="monospace" font-weight="bold" font-size="19" letter-spacing="2">MCP</text>
    ${repeat(12,i=>`<path d="M${150+8*i} 242v15" stroke="#47574e" stroke-width="3.3"/>`)}
    <rect x="277" y="245" width="18" height="8" rx="4" fill="#59ef8f" stroke-width="2"/>
    <rect x="307" y="239" width="27" height="23" rx="5" fill="#37453c" stroke-width="2"/>
    <rect x="306" y="236" width="26" height="19" rx="4" fill="#ff845a" stroke-width="2"/>
    <path d="M319 241v8" stroke-width="2"/>
  </g>
  <!-- Keyboard. -->
  <g transform="matrix(1 .115 -.88 .49 154 390)">
    <path d="M0 2H386L405 27V157H17L0 137Z" fill="#89978c" stroke-width="4"/>
    <path d="M1 132H385L404 157H20Z" fill="#cdceb8" stroke-width="3"/>
    <rect width="386" height="137" rx="8" fill="#fcf8df" stroke-width="4"/>
    <rect x="7" y="6" width="372" height="124" rx="6" fill="#65756a" stroke-width="2"/>
    ${keyboard()}
  </g>
  <use href="#spark" transform="translate(70 181) scale(1.12)" fill="#60eca0" stroke-width="2.5"/>
  <use href="#spark" transform="translate(42 213) scale(.58)" fill="#ffae69" stroke-width="3.5"/>
  <use href="#spark" transform="translate(624 69)" fill="#60eca0" stroke-width="2.5"/>
  <g stroke-width="4"><path d="m74 81 16 8m-6-33 18 19m10-30 4 19"/><path d="m599 181 18-6m-22-11 14-14"/></g>
</svg>`;
}

module.exports = { terminal };
