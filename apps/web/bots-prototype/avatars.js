/* Vela Bots — hand-drawn sticker food mascot avatars.
   Classic script, zero dependencies, no ids, no external assets.
   window.botAvatar(icon, size) -> inline SVG string. */
(function (root) {
  'use strict';

  var INK = '#4A372B';
  var HALO = '#FFFDF8';
  var VIEW = '0 0 64 64';

  function field(fill) {
    return '<circle cx="32" cy="32" r="31" fill="' + fill + '"/>' +
      '<circle cx="32" cy="32" r="29.4" fill="none" stroke="#FFFFFF" stroke-opacity=".55" stroke-width="1.1"/>' +
      '<path d="M10 24A22.5 22.5 0 0 1 46 10" fill="none" stroke="#FFFFFF" stroke-opacity=".42" stroke-width="2" stroke-linecap="round"/>';
  }

  function ground() {
    return '<ellipse cx="32" cy="54.5" rx="16" ry="2.5" fill="' + INK + '" opacity=".1"/>';
  }

  function sticker(path, fill) {
    return '<path d="' + path + '" fill="' + fill + '" stroke="' + HALO + '" stroke-width="5.4" stroke-linejoin="round" stroke-linecap="round"/>' +
      '<path d="' + path + '" fill="' + fill + '"/>';
  }

  function edge(path, width) {
    return '<path d="' + path + '" fill="none" stroke="' + INK + '" stroke-width="' + (width || 2.2) + '" stroke-linejoin="round" stroke-linecap="round"/>';
  }

  function dot(x, y, r, fill, opacity) {
    return '<circle cx="' + x + '" cy="' + y + '" r="' + r + '" fill="' + fill + '" opacity="' + (opacity === undefined ? 1 : opacity) + '"/>';
  }

  function blush(x, y, rx, ry, color, opacity) {
    return '<ellipse cx="' + x + '" cy="' + y + '" rx="' + rx + '" ry="' + ry + '" fill="' + color + '" opacity="' + opacity + '"/>';
  }

  /* Matcha — serene, knowing chawan with tea leaves and a bamboo whisk. */
  function matcha() {
    var leafA = 'M22 27C15 26 10 20 12 12C20 12 25 18 22 27Z';
    var leafB = 'M25 27C24 19 28 13 35 12C36 20 32 26 25 27Z';
    var bowl = 'M13 31C13 43.5 20.5 50.5 32 50.5C43.5 50.5 51 43.5 51 31Z';
    var tines = 'M43 21.5C39.5 23.5 38.5 27.5 39.5 31H51C52 27.5 51 23.5 47.5 21.5Z';

    return field('#DFEBD0') + ground() +
      /* tea leaves */
      sticker(leafA, '#6F9E50') + edge(leafA, 1.8) +
      edge('M14 15C17 19 19 22 21 25', 1.1) +
      sticker(leafB, '#8FBA6B') + edge(leafB, 1.8) +
      edge('M33 15C31 19 28 23 26 25.5', 1.1) +
      /* chasen whisk */
      '<path d="M45.3 9.5V22" fill="none" stroke="' + HALO + '" stroke-width="6.4" stroke-linecap="round"/>' +
      '<rect x="43" y="9" width="4.6" height="14" rx="2.3" fill="#E2BC7E" stroke="' + INK + '" stroke-width="1.8"/>' +
      '<path d="M45.3 11.5V20" stroke="#F7E2B6" stroke-width="1.2" stroke-linecap="round" opacity=".85"/>' +
      sticker(tines, '#EFD5A1') + edge(tines, 1.8) +
      edge('M42 23L41.5 30.5', 1) +
      edge('M45.3 22.5V30.5', 1) +
      edge('M48.6 23L49.2 30.5', 1) +
      /* ceramic foot */
      '<path d="M25 49.5V53.5C28.5 55 35.5 55 39 53.5V49.5Z" fill="#E8DCC6" stroke="' + INK + '" stroke-width="1.9" stroke-linejoin="round"/>' +
      /* bowl */
      sticker(bowl, '#F7F0E3') +
      '<path d="M15.5 34C16.5 43.5 22.5 48.5 32 49C24 48 19 43 18.5 34Z" fill="#E5D8C0" opacity=".65"/>' +
      '<path d="M17.5 35.5C18.5 39 20.5 41.5 23 43" fill="none" stroke="#FFFFFF" stroke-width="1.8" stroke-linecap="round" opacity=".8"/>' +
      blush(19.5, 43.5, 3, 1.9, '#E89B88', .55) +
      blush(44.5, 43.5, 3, 1.9, '#E89B88', .55) +
      edge('M22.5 37.4L27 36.8', 1.3) +
      edge('M37 36.8L41.5 37.4', 1.3) +
      edge('M22 40.5Q25 43 28 40.2', 2.1) +
      edge('M36 40.2Q39 43 42 40.5', 2.1) +
      edge('M29 45.8Q32.5 48.2 36 45.2', 2.1) +
      edge(bowl, 2.2) +
      /* matcha surface */
      '<ellipse cx="32" cy="31" rx="19" ry="4.8" fill="' + HALO + '" stroke="' + HALO + '" stroke-width="3.6"/>' +
      '<ellipse cx="32" cy="31" rx="19" ry="4.8" fill="#86AF5E" stroke="' + INK + '" stroke-width="2.1"/>' +
      '<path d="M22.5 30.5C26.5 28.8 34 28.8 38 30.5" fill="none" stroke="#C8DFAC" stroke-width="1.5" stroke-linecap="round" opacity=".85"/>' +
      dot(26, 32.2, .9, '#C8DFAC', .8) + dot(35, 31.8, .7, '#C8DFAC', .75);
  }

  /* Katsu — punchy golden cutlet with a wink and panko crumbs. */
  function katsu() {
    var cutlet = 'M12 33C11.5 27 15 21.5 21 19.5C25 17 30 16.5 35 17.5C40 16.5 46 18.5 50 22.5C54 26.5 54.5 32 52 37C50 42 44 45.5 37 46.5C31 47.5 24 46.5 19 43.5C14.5 40.5 12.5 37 12 33Z';
    var crumbs =
      edge('M18 24.5L20.2 23.5', 1.6) +
      edge('M27 21.5H29.5', 1.6) +
      edge('M43.5 22.8L45.6 24', 1.6) +
      edge('M47.8 29.8L50 30.4', 1.6) +
      edge('M16.5 33.5L18.5 32.8', 1.6) +
      edge('M46 38.8L48 37.6', 1.6) +
      edge('M23.5 42.5L25.7 43.4', 1.6) +
      edge('M38 43.8H40.3', 1.6) +
      dot(30.5, 23, .9, '#C68433', .55) +
      dot(41.5, 26.5, .9, '#FBE0A4', .9) +
      dot(15, 29.5, .8, '#C68433', .5) +
      dot(49, 34.5, .9, '#FBE0A4', .85) +
      dot(29, 44.8, .8, '#C68433', .55);

    return field('#F6E2BE') + ground() +
      dot(8.5, 21, 1.8, '#E9A84B', .95) +
      '<circle cx="8.5" cy="21" r="1.8" fill="none" stroke="' + INK + '" stroke-width="1" opacity=".65"/>' +
      dot(55.5, 44.5, 1.6, '#E9A84B', .95) +
      '<circle cx="55.5" cy="44.5" r="1.6" fill="none" stroke="' + INK + '" stroke-width="1" opacity=".65"/>' +
      sticker(cutlet, '#E9A84B') +
      '<path d="M13.5 36C17 42 25 45.5 34 45.5C42 45.5 49 42 52 36C51.5 40.5 47 44.5 40 46.2C30 48 20 45 15.5 40.5C14 38.8 13.5 37.5 13.5 36Z" fill="#C9802E" opacity=".5"/>' +
      '<path d="M17.5 26.5C21.5 22 27 20 33 20.5" fill="none" stroke="#FCE0A2" stroke-width="2.4" stroke-linecap="round" opacity=".8"/>' +
      crumbs +
      blush(19.5, 36.5, 3, 1.8, '#DE7F66', .48) +
      blush(45, 35.8, 3, 1.8, '#DE7F66', .48) +
      edge('M22.5 26.8Q25 25.2 27.6 26.4', 1.5) +
      '<ellipse cx="25" cy="31.5" rx="2.4" ry="2.7" fill="' + INK + '"/>' +
      dot(24.2, 30.5, .85, '#FFFFFF', .95) +
      edge('M37 31.5Q40 28.5 43 31.5', 2.2) +
      '<path d="M28 36.4Q33.5 38 39.5 35.7C38.5 43.5 29.5 44 28 36.4Z" fill="' + INK + '"/>' +
      '<ellipse cx="34" cy="40.2" rx="2.1" ry="1.2" fill="#E98C7C"/>' +
      edge(cutlet, 2.2);
  }

  /* Daifuku — powdery ivory-pink mochi, bright-eyed and shyly pouty. */
  function daifuku() {
    var mochi = 'M15 34C15 22.5 22 15.5 32 15.5C42 15.5 49.5 22.5 49.5 34C49.5 44.5 42 50.5 32 50.5C22 50.5 15 44.5 15 34Z';

    return field('#F6E6E4') + ground() +
      sticker(mochi, '#FCF5F0') +
      '<path d="M17 41C22 47.5 42 48.5 47.5 41C46 47.5 39.5 50.5 32 50.5C24 50.5 19 47.5 17 41Z" fill="#F2CFD6" opacity=".78"/>' +
      '<path d="M20 24C22.5 20 26 18.5 30 18" fill="none" stroke="#FFFFFF" stroke-width="2.2" stroke-linecap="round" opacity=".9"/>' +
      edge('M29.5 15.8Q32 12.8 34.5 15.8', 1.3) +
      dot(22, 21, 1.1, '#FFFFFF', .9) +
      dot(27, 18.5, .9, '#FFFFFF', .85) +
      dot(41.5, 21.5, 1.1, '#FFFFFF', .9) +
      dot(45, 26, .8, '#FFFFFF', .85) +
      dot(19.5, 28, .8, '#FFFFFF', .8) +
      blush(20, 37.5, 3.5, 2.2, '#EE9FA8', .62) +
      blush(44, 37.5, 3.5, 2.2, '#EE9FA8', .62) +
      edge('M18.5 38L20.5 36.5', 1) +
      edge('M21 38.8L23 37.3', 1) +
      edge('M41 38.8L43 37.3', 1) +
      edge('M43.5 38L45.5 36.5', 1) +
      edge('M22.5 28Q25 26.8 27.5 28', 1.3) +
      edge('M36.5 28Q39 26.8 41.5 28', 1.3) +
      '<ellipse cx="25" cy="33" rx="2.2" ry="2.6" fill="' + INK + '"/>' +
      dot(24.2, 32, .75, '#FFFFFF', .95) +
      '<ellipse cx="39" cy="33" rx="2.2" ry="2.6" fill="' + INK + '"/>' +
      dot(38.2, 32, .75, '#FFFFFF', .95) +
      edge('M21.9 30.4L20.4 29', 1.3) +
      edge('M42.1 30.4L43.6 29', 1.3) +
      edge('M28.5 39.5Q30.5 42 32 39.5Q33.5 42 35.5 39.5', 1.9) +
      edge('M24 47Q32 49 40 47', 1) +
      edge(mochi, 2.2);
  }

  /* Gyoza — pleated apricot crescent with a raised-brow smirk. */
  function gyoza() {
    var dumpling = 'M10 39.5C10 34 12.5 28.5 16.5 25C17.5 22 20.5 20.5 23.5 21C25 18.5 28.5 17.5 32 17.5C35.5 17.5 39 18.5 40.5 21C43.5 20.5 46.5 22 47.5 25C51.5 28.5 54 34 54 39.5C54 43.5 46 46 32 46C18 46 10 43.5 10 39.5Z';
    var pleats =
      edge('M17.5 25.5C18.8 28.5 19.2 30.5 19 32', 1.5) +
      edge('M23.5 21.5C24.8 25 25.2 28 25 30.5', 1.5) +
      edge('M30 19C31 23 31.2 27 31 30', 1.5) +
      edge('M36.5 19.5C36.5 23.5 36 27 35.5 30.5', 1.5) +
      edge('M43 22C42.5 25.5 41.5 28.5 40.5 31.5', 1.5);

    return field('#F8E6D2') + ground() +
      edge('M25 13C23.5 11 26.5 9.5 25 7.5', 1.3) +
      edge('M38 12.5C36.5 10.5 39.5 9 38 7', 1.3) +
      sticker(dumpling, '#F3C88C') +
      '<path d="M12 41C16 44 23 45.5 32 45.5C41 45.5 48 44 52 41C50 44 43 46 32 46C21 46 14 44 12 41Z" fill="#CE8A4C" opacity=".72"/>' +
      '<path d="M15 36C16.5 31 19.5 27.5 23 25.5" fill="none" stroke="#FFE7C2" stroke-width="2" stroke-linecap="round" opacity=".8"/>' +
      pleats +
      blush(18.5, 40, 3, 1.7, '#E58E72', .5) +
      blush(45.5, 40, 3, 1.7, '#E58E72', .5) +
      edge('M22 33.2Q25 31.8 28 33.2', 1.5) +
      edge('M36 32.2Q39 30 42.5 32.4', 1.6) +
      '<ellipse cx="25" cy="37.2" rx="2.1" ry="2.4" fill="' + INK + '"/>' +
      dot(24.3, 36.3, .7, '#FFFFFF', .95) +
      '<ellipse cx="39" cy="37.2" rx="2.1" ry="2.4" fill="' + INK + '"/>' +
      dot(38.3, 36.3, .7, '#FFFFFF', .95) +
      edge('M29.5 41.5Q34.5 43.5 39.5 40', 2.1) +
      edge('M39.5 40L40.8 39.2', 1.3) +
      edge(dumpling, 2.2);
  }

  var ART = {
    matcha: matcha,
    katsu: katsu,
    daifuku: daifuku,
    gyoza: gyoza
  };

  root.botAvatar = function botAvatar(icon, size) {
    var n = Number(size);
    if (!isFinite(n) || n <= 0) n = 64;
    n = Math.round(n * 100) / 100;
    var key = typeof icon === 'string' ? icon.toLowerCase() : '';
    var draw = Object.prototype.hasOwnProperty.call(ART, key) ? ART[key] : gyoza;
    return '<svg xmlns="http://www.w3.org/2000/svg" width="' + n + '" height="' + n +
      '" viewBox="' + VIEW + '" aria-hidden="true" focusable="false" role="presentation">' +
      draw() + '</svg>';
  };
})(typeof window !== 'undefined' ? window : globalThis);
