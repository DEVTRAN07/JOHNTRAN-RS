// Navigation/cooldown exemption policy lives in Rust. These constant lists are
// exported for existing UI/command integrations and are not used to decide.
const NAV_WORDS = ["next", "prev", "previous", "back", "prevpage", "nextpage", "out", "exit", "close"];
const MENU_NAMES = ["menu", "help", "menu2"];
const listenerPolicy = require("../runtime/listenerPolicy");

function isNavigation(commandName, content, prefix) {
  return listenerPolicy.isNavigation(commandName, content, prefix);
}

function isCommandNav(commandName, content, prefix) {
  return listenerPolicy.isCommandNav(commandName, content, prefix);
}

module.exports = {
  isNavigation,
  isCommandNav,
  isMenuNav: isNavigation,
  NAV_WORDS,
  MENU_NAMES
};
