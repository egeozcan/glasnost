// One short-lived pairing per code. Only phase and expiration live in a
// socket attachment, so hibernation needs no stored connection descriptions.
export const lifetime = 180000;

export function pathOf(path) {
  return /^\/v1\/([0-9A-HJKMNP-TV-Z]{8})\/(host|guest)$/.exec(path)?.slice(1) ?? null;
}

export function admit(ctx, role, socket, now) {
  const [host] = ctx.getWebSockets("host");
  if (role === "host") {
    if (ctx.getWebSockets().length) return false;
    ctx.acceptWebSocket(socket, ["host"]);
    socket.serializeAttachment({ phase: "waiting", expires: now + lifetime });
    socket.send("ready");
  } else {
    const state = host?.deserializeAttachment();
    if (state?.phase !== "waiting" || now >= state.expires) return false;
    ctx.acceptWebSocket(socket, ["guest"]);
    host.serializeAttachment({ ...state, phase: "offer" });
    host.send("guest");
  }
  return true;
}

export function forward(ctx, sender, message, now) {
  const [host] = ctx.getWebSockets("host");
  const [guest] = ctx.getWebSockets("guest");
  const state = host?.deserializeAttachment();
  if (!state || !guest || now >= state.expires || typeof message !== "string" ||
      message.length > 32768 || !/^GL1\.[A-Za-z0-9_-]+$/.test(message)) {
    finish(ctx);
    return;
  }
  if (sender === host && state.phase === "offer") {
    host.serializeAttachment({ ...state, phase: "answer" });
    guest.send(message);
    return;
  }
  if (sender === guest && state.phase === "answer") {
    host.serializeAttachment({ ...state, phase: "done" });
    host.send(message);
  }
  finish(ctx);
}

export function finish(ctx) {
  for (const socket of ctx.getWebSockets()) {
    if (socket.readyState < 2) socket.close(1000, "Room code closed");
  }
}
