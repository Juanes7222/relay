"use strict";

const token = window.location.hash.slice(1);
const launch = document.querySelector("#launch");
if (/^[A-Za-z0-9_-]{43}$/.test(token) && launch) {
  window.history.replaceState(null, "", window.location.pathname);
  launch.elements.namedItem("code").value = token;
  launch.submit();
}
