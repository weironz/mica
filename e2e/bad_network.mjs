// Networks that behave badly, for the scripts that go through the app on them.
const sleep = ms => new Promise(done => setTimeout(done, ms));

export const NETWORKS = {
  // The control: what fails here is not about timing.
  good: {},
  // Live connections open late: pages show their cached or REST copy first.
  'late sync': { socketDelay: 1500 },
  // Replies are what the server had when asked, and arrive late and out of order.
  'old replies': { replyDelays: [1400, 200], socketDelay: 300 },
  // Connections go silent for a moment, lose what was sent meanwhile, and close.
  'lost connections': { cutEvery: 900 },
  // Someone else changes the same page and the same workspace at the same time.
  'busy colleague': { socketDelay: 700, colleague: true },
  // No network at all from just after the page opened until everything is done.
  offline: { offline: true, only: /^(write|tick|undo|keep typing|compose|paste)/ },
};

/** Puts a browser context behind a network that `fault` describes; `null` is a good one. */
export async function badNetwork(context) {
  const network = { fault: null, cut: async () => {} };
  const sockets = new Set();
  let replies = 0;
  await context.route('**/api/**', async route => {
    const delays = network.fault?.replyDelays;
    try {
      if (!delays) return await route.continue();
      const response = await route.fetch();
      await sleep(delays[replies++ % delays.length]);
      await route.fulfill({ response });
    } catch { /* the page went away */ }
  });
  await context.routeWebSocket(/\/ws\/workspaces\//, async socket => {
    if (network.fault?.socketDelay) await sleep(network.fault.socketDelay);
    const server = socket.connectToServer();
    const link = { silent: false };
    sockets.add(link);
    socket.onMessage(message => { if (!link.silent) server.send(message); });
    server.onMessage(message => { if (!link.silent) socket.send(message); });
    link.close = () => {
      sockets.delete(link);
      return Promise.allSettled([server.close(), socket.close({ code: 1012 })]);
    };
  });
  network.cut = async () => {
    const now = [...sockets];
    for (const link of now) link.silent = true;
    await sleep(250);
    await Promise.all(now.map(link => link.close()));
  };
  return network;
}

/** When one case has the bad network: from `disturb` until `settle`. */
export function disturbance(context, network, fault) {
  let running = true;
  let cutting;
  return {
    // From here on the network is bad.
    async disturb() {
      network.fault = fault;
      if (fault.cutEvery) {
        cutting = (async () => {
          for (let i = 0; i < 4 && running; i += 1) { await network.cut(); await sleep(fault.cutEvery); }
        })();
      }
    },
    // The page is on the screen: whatever comes next happens without a network.
    async opened() {
      if (fault.offline) await context.setOffline(true);
    },
    async settle() {
      await cutting;
      await sleep(2200);
      if (fault.offline) await context.setOffline(false);
      network.fault = null;
    },
    /** Back to a good network, whatever happened. */
    async stop() {
      running = false;
      await cutting;
      await context.setOffline(false);
      network.fault = null;
    },
  };
}
