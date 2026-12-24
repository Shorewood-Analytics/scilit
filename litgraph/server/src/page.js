// Makes waiting easier. Every page works without this script too.
"use strict";

// What happens while a page stays the same is said here, for people who hear the page.
const say = document.createElement("p");
say.setAttribute("role", "status");
say.className = "hint";
document.addEventListener("DOMContentLoaded", () => {
  document.querySelector("main")?.append(say);
  const work = document.getElementById("work");
  if (work) follow(work);
});

// A second press on the way to the next page must not send a form twice.
addEventListener("submit", (e) => {
  const form = e.target;
  if ((e.submitter?.formMethod || form.method) !== "post") return;
  if (form.dataset.sent) return e.preventDefault();
  form.dataset.sent = "yes";
  say.textContent = "Working…";
  // Beside the button that was pressed, where the eyes are.
  if (e.submitter) e.submitter.closest("p, div, form").after(say);
});
// Coming back to a page, everything can be pressed again.
addEventListener("pageshow", () => {
  say.textContent = "";
  document.querySelectorAll("form[data-sent]").forEach((f) => delete f.dataset.sent);
});

const pause = (ms) => new Promise((done) => setTimeout(done, ms));

// Shows what a piece of work says, and goes on to its result.
async function follow(box) {
  let seen = Number(box.dataset.seen);
  let failed = 0;
  while (failed < 100) {
    let news;
    try {
      const answer = await fetch(`${box.dataset.at}?as=json&seen=${seen}`);
      if (!answer.ok) return location.reload();
      news = await answer.json();
      failed = 0;
    } catch {
      failed += 1;
      await pause(3000);
      continue;
    }
    for (const line of news.said.slice(seen)) {
      const p = document.createElement("p");
      p.textContent = line;
      box.append(p);
      say.textContent = line;
    }
    seen = news.said.length;
    if (news.to) return location.replace(news.to);
    // Not more often than anybody can listen to.
    await pause(1500);
  }
}
