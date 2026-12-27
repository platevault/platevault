/* PlateVault round 2: behaviour the mockups need to prove the table and tooltip rules.
   - ?theme=light|dark pins a theme (otherwise the OS setting applies)
   - every .col-resize handle resizes its column (pointer); widths persist per table id in sessionStorage
   - every truncated cell (.trunc, td, .path) shows its full text in a tooltip on hover and focus
   - [data-tip] shows its tip (disabled buttons give their reason this way)
   - a row with data-href opens on click anywhere outside its own controls */
(function () {
  'use strict';
  var theme = new URLSearchParams(location.search).get('theme');
  if (theme === 'light' || theme === 'dark') document.documentElement.classList.add('theme-' + theme);

  var tip = document.createElement('div');
  tip.className = 'tooltip tooltip-float';
  tip.setAttribute('role', 'tooltip');
  tip.hidden = true;
  document.addEventListener('DOMContentLoaded', function () { document.body.appendChild(tip); });

  function isTruncated(el) {
    if (el.classList.contains('path')) {
      var head = el.querySelector('.path-head');
      return head ? head.scrollWidth > head.clientWidth + 1 : false;
    }
    return el.scrollWidth > el.clientWidth + 1;
  }
  function show(text, x, y) {
    tip.textContent = text;
    tip.hidden = false;
    var w = tip.offsetWidth, h = tip.offsetHeight;
    var left = Math.min(x + 12, window.innerWidth - w - 8);
    var top = y + 18 + h > window.innerHeight ? y - h - 10 : y + 18;
    tip.style.left = left + 'px';
    tip.style.top = top + 'px';
  }
  function hide() { tip.hidden = true; }
  function tipTarget(node) {
    if (!node || !node.closest) return null;
    var t = node.closest('[data-tip]');
    if (t) return { el: t, text: t.getAttribute('data-tip') };
    var c = node.closest('.path, .trunc, .tbl td, .cards td, .facts dd, .proj-head dd, .row-sub > span:last-child, .row-title');
    if (c && isTruncated(c)) return { el: c, text: c.getAttribute('data-full') || c.textContent.replace(/\s+/g, ' ').trim() };
    return null;
  }
  document.addEventListener('mouseover', function (e) {
    var t = tipTarget(e.target);
    if (t) show(t.text, e.clientX, e.clientY); else hide();
  });
  document.addEventListener('mousemove', function (e) { if (!tip.hidden) show(tip.textContent, e.clientX, e.clientY); });
  document.addEventListener('focusin', function (e) {
    var t = tipTarget(e.target);
    if (t) { var r = t.el.getBoundingClientRect(); show(t.text, r.left, r.bottom - 10); }
  });
  document.addEventListener('focusout', hide);
  document.addEventListener('scroll', hide, true);

  document.addEventListener('click', function (e) {
    var row = e.target.closest && e.target.closest('tr[data-href]');
    if (!row || e.target.closest('button, a, input, label, select, .col-resize')) return;
    location.href = row.getAttribute('data-href');
  });

  document.addEventListener('pointerdown', function (e) {
    var h = e.target.closest && e.target.closest('.col-resize');
    if (!h) return;
    e.preventDefault();
    var th = h.parentElement, startX = e.clientX, startW = th.getBoundingClientRect().width;
    var min = parseInt(th.getAttribute('data-min') || '56', 10);
    h.classList.add('is-dragging');
    h.setPointerCapture(e.pointerId);
    function move(ev) { th.style.width = Math.max(min, startW + ev.clientX - startX) + 'px'; }
    function up() {
      h.classList.remove('is-dragging');
      h.removeEventListener('pointermove', move);
      h.removeEventListener('pointerup', up);
      var table = th.closest('table');
      if (table && table.id) {
        var widths = Array.prototype.map.call(table.tHead.rows[0].cells, function (c) { return c.style.width || ''; });
        try { sessionStorage.setItem('pv-cols-' + table.id, JSON.stringify(widths)); } catch (err) { /* storage off */ }
      }
    }
    h.addEventListener('pointermove', move);
    h.addEventListener('pointerup', up);
  });
  document.addEventListener('dblclick', function (e) {
    var h = e.target.closest && e.target.closest('.col-resize');
    if (h) h.parentElement.style.width = '';
  });
  document.addEventListener('DOMContentLoaded', function () {
    Array.prototype.forEach.call(document.querySelectorAll('input[data-indeterminate]'), function (el) { el.indeterminate = true; });
    Array.prototype.forEach.call(document.querySelectorAll('table[id]'), function (table) {
      var saved;
      try { saved = JSON.parse(sessionStorage.getItem('pv-cols-' + table.id) || 'null'); } catch (err) { saved = null; }
      if (!saved || !table.tHead) return;
      Array.prototype.forEach.call(table.tHead.rows[0].cells, function (c, i) { if (saved[i]) c.style.width = saved[i]; });
    });
  });
})();
