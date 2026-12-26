#include <KAbstractFileItemActionPlugin>
#include <KFileItem>
#include <KFileItemListProperties>
#include <KOverlayIconPlugin>
#include <KPluginFactory>
#include <KPluginMetaData>
#include <QAction>
#include <QApplication>
#include <QDir>
#include <QEventLoop>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QLocalServer>
#include <QLocalSocket>
#include <QPluginLoader>
#include <QSemaphore>
#include <QTemporaryDir>
#include <QThread>
#include <QTimer>
#include <QWidget>
#include <cstdlib>
#include <iostream>
#include <sys/stat.h>

namespace {
void require(bool condition, const char *message) {
  if (!condition) {
    std::cerr << message << '\n';
    std::exit(1);
  }
}
// Exercise the loaded action through a private socket. A refusal must end
// the request, even if a daemon does not understand the selected-mount verb.
void checkAction(KAbstractFileItemActionPlugin *plugin,
                 const QJsonArray &accounts, bool direct,
                 const QJsonObject &expected = {},
                 const QStringList &paths = {"/cloud/team/item"},
                 bool cachedOnly = false, bool stop = false) {
  const auto endpoint =
      qEnvironmentVariable("XDG_RUNTIME_DIR") + "/cirrove/control.sock";
  QSemaphore ready;
  QList<QByteArray> requests;
  auto *server = QThread::create([&] {
    QLocalServer listener;
    require(listener.listen(endpoint), "cannot start synthetic service");
    ready.release();
    while (!QThread::currentThread()->isInterruptionRequested()) {
      if (!listener.waitForNewConnection(20))
        continue;
      auto *client = listener.nextPendingConnection();
      require(client &&
                  (client->canReadLine() || client->waitForReadyRead(1000)),
              "missing plugin request");
      const auto line = client->readLine().trimmed();
      requests.append(line);
      QJsonObject reply;
      if (line == "status") {
        reply = {{"accounts", accounts}};
      } else if (line.startsWith("paths-selected ")) {
        const QJsonObject state{{"path", "item"},
                                {"cached_only", cachedOnly},
                                {"kind", direct ? "file" : "folder"},
                                {"pinned", direct ? "direct" : ""}};
        reply = {{"states", QJsonArray{state}}};
      } else {
        reply = {{"refusal", "unsupported"}};
      }
      client->write(QJsonDocument(reply).toJson(QJsonDocument::Compact));
      require(client->waitForBytesWritten(1000),
              "failed to send synthetic response");
      client->disconnectFromServer();
    }
  });
  server->start();
  require(ready.tryAcquire(1, 2000), "synthetic service did not start");
  QWidget parent;
  KFileItemList items;
  for (const auto &path : paths) {
    items.append(KFileItem(QUrl::fromLocalFile(path),
                           direct ? "text/plain" : "inode/directory",
                           direct ? S_IFREG : S_IFDIR));
  }
  const auto actions = plugin->actions(KFileItemListProperties(items), &parent);
  if (!expected.isEmpty()) {
    require(actions.size() == (cachedOnly ? 2 : 1), "wrong offline actions");
    QEventLoop loop;
    bool refused = false;
    QObject::connect(plugin, &KAbstractFileItemActionPlugin::error, &loop,
                     [&](const QString &) {
                       refused = true;
                       loop.quit();
                     });
    QTimer::singleShot(2000, &loop, &QEventLoop::quit);
    actions.at(stop ? 1 : 0)->trigger();
    if (!refused)
      loop.exec();
    require(refused, "the selected request refusal must be surfaced");
  }
  server->requestInterruption();
  require(server->wait(2000), "synthetic service did not stop");
  delete server;
  if (expected.isEmpty()) {
    require(actions.isEmpty() && requests.size() == 1,
            "unsafe mount must not offer actions or query paths");
    return;
  }
  require(requests.size() == 3 && requests[0] == "status" &&
              requests[1].startsWith("paths-selected "),
          "exactly one mutation, without fallback");
  auto selection = expected;
  selection.remove("path");
  selection.remove("recursive");
  const QJsonObject lookup{{"selection", selection},
                           {"paths", QJsonArray{"item"}}};
  require(QJsonDocument::fromJson(
              requests[1].mid(QByteArray("paths-selected ").size()))
                  .object() == lookup,
          "path lookup must use the selected mount");
  const auto verb = direct && (!cachedOnly || stop)
                        ? QByteArray("unpin-selected ")
                        : QByteArray("pin-selected ");
  require(requests[2].startsWith(verb),
          "offline action must use the selected-mount verb");
  require(
      QJsonDocument::fromJson(requests[2].mid(verb.size())).object() ==
          expected,
      "offline action must send the original full identity and relative path");
}

void checkSelection(KAbstractFileItemActionPlugin *plugin) {
  QJsonObject account{{"label", "Team"},        {"account_id", "two"},
                      {"provider", "onedrive"}, {"drive_id", "drive"},
                      {"root_id", "root"},      {"mount_path", "/cloud/team"},
                      {"mounted", true},        {"recovery_only", false}};
  auto parent = account;
  parent["label"] = "Parent";
  parent["account_id"] = "one";
  parent["mount_path"] = "/cloud";
  checkAction(plugin, {account, account}, false);
  for (bool stop : {false, true}) {
    checkAction(plugin, {parent, account}, true,
                {{"label", "Team"},
                 {"account", "two"},
                 {"provider", "onedrive"},
                 {"drive", "drive"},
                 {"root", "root"},
                 {"mount", "/cloud/team"},
                 {"path", "item"},
                 {"recursive", false}},
                {"/cloud/team/item"}, true, stop);
  }
  for (const auto *provider :
       {"onedrive", "googledrive", "dropbox", "nextcloud", "icloud"}) {
    account["provider"] = provider;
    for (bool direct : {false, true}) {
      checkAction(plugin, {parent, account}, direct,
                  {{"label", "Team"},
                   {"account", "two"},
                   {"provider", provider},
                   {"drive", "drive"},
                   {"root", "root"},
                   {"mount", "/cloud/team"},
                   {"path", "item"},
                   {"recursive", !direct}});
    }
  }
  for (const auto *field :
       {"label", "account_id", "provider", "drive_id", "root_id",
        "recovery_only", "mount_path", "mounted"}) {
    auto incomplete = account;
    incomplete.remove(field);
    checkAction(plugin, {parent, incomplete}, false);
    incomplete[field] = " ";
    checkAction(plugin, {parent, incomplete}, false);
  }
  for (const auto *field : {"mount_path", "label", "account_id"}) {
    auto ambiguous = parent;
    ambiguous[field] = account.value(field);
    checkAction(plugin, {account, ambiguous}, false);
  }
  checkAction(plugin, {parent, account}, false, {},
              {"/cloud/item", "/cloud/team/item"});
  checkAction(plugin, {parent, account}, false, {}, {"/cloud/team"});
  account["recovery_only"] = true;
  checkAction(plugin, {parent, account}, false);
}
void checkOverlay(QPluginLoader &loader) {
  QLocalServer listener;
  require(listener.listen(qEnvironmentVariable("XDG_RUNTIME_DIR") +
                          "/cirrove/control.sock"),
          "private overlay socket unavailable");
  const QUrl url = QUrl::fromLocalFile("/cloud/team/item");
  QLocalSocket *stream = nullptr;
  QLocalSocket *delayed = nullptr;
  int phase = 0;
  bool shown = false;
  QEventLoop loop;
  QObject::connect(&listener, &QLocalServer::newConnection, &loop, [&] {
    auto *client = listener.nextPendingConnection();
    QObject::connect(client, &QLocalSocket::readyRead, &loop, [&, client] {
      if (!client->canReadLine())
        return;
      const auto line = client->readLine().trimmed();
      if (line == "subscribe") {
        stream = client;
        stream->write("{\"event\":\"ready\"}\n");
        return;
      }
      const auto id = phase == 0 ? "first" : "second";
      QJsonObject reply;
      if (line == "status") {
        const QJsonObject mount{{"account_id", id},
                                {"label", "Team"},
                                {"mount_path", "/cloud/team"},
                                {"provider", "onedrive"},
                                {"mounted", true},
                                {"recovery_only", false},
                                {"drive_id", "drive"},
                                {"root_id", "root"}};
        reply = {{"accounts", QJsonArray{mount}}};
      } else {
        const QByteArray verb("paths-selected ");
        require(line.startsWith(verb), "overlay must use selected paths");
        const auto body =
            QJsonDocument::fromJson(line.mid(verb.size())).object();
        require(body["selection"].toObject()["account"] == id &&
                    body["paths"].toArray() == QJsonArray{"item"},
                "overlay used wrong account or relative path");
        if (phase == 0) {
          delayed = client;
          phase = 1;
          stream->write(
              "{\"event\":\"mount\",\"account_id\":\"second\",\"mounted\":true,"
              "\"label\":\"Team\",\"mount_path\":\"/cloud/team\"}\n");
          return;
        }
        phase = 2;
        reply = {{"states", QJsonArray{QJsonObject{{"path", "item"},
                                                   {"kind", "file"},
                                                   {"pinned", "direct"},
                                                   {"size", 5},
                                                   {"resident", 0}}}}};
      }
      client->write(QJsonDocument(reply).toJson(QJsonDocument::Compact));
      client->disconnectFromServer();
      if (delayed && phase == 1) {
        delayed->write(
            R"({"states":[{"path":"item","kind":"file","pinned":"direct","size":5,"resident":5}]})");
        delayed->disconnectFromServer();
        delayed = nullptr;
      }
    });
  });
  auto *overlay = qobject_cast<KOverlayIconPlugin *>(loader.instance());
  require(overlay, "the overlay module does not export KOverlayIconPlugin");
  QObject::connect(
      overlay, &KOverlayIconPlugin::overlaysChanged, &loop,
      [&](const QUrl &path, const QStringList &icons) {
        if (icons.isEmpty())
          return;
        require(path == url && phase == 2 &&
                    icons == QStringList{"io.github.Dandiccf.Cirrove-fetching"},
                "stale overlay reached the selected file");
        shown = true;
        loop.quit();
      });
  overlay->getOverlays(url);
  QTimer::singleShot(3000, &loop, &QEventLoop::quit);
  loop.exec();
  require(shown, "selected mount overlay did not arrive");
}

} // namespace

int main(int argc, char **argv) {
  QTemporaryDir runtime(QDir::tempPath() + "/d-XXXXXX");
  require(runtime.isValid() && QDir(runtime.path()).mkdir("cirrove"),
          "private runtime directory required");
  qputenv("XDG_RUNTIME_DIR", runtime.path().toUtf8());
  qputenv("QT_QPA_PLATFORM", "offscreen");
  QApplication application(argc, argv);
  require(argc == 3, "expected the action and overlay plugin paths");

  QPluginLoader actionLoader(QString::fromLocal8Bit(argv[1]));
  KPluginMetaData actionMetadata(actionLoader);
  require(actionMetadata.isValid(),
          "the action plugin has no valid KDE metadata");
  require(actionMetadata.pluginId() == QLatin1String("cirrovefileitemaction"),
          "the action plugin id changed");
  require(
      actionMetadata.supportsMimeType(QStringLiteral("text/plain")) &&
          actionMetadata.supportsMimeType(QStringLiteral("image/png")) &&
          actionMetadata.supportsMimeType(QStringLiteral("inode/directory")),
      "the action is not discoverable for ordinary files and folders");
  require(qobject_cast<KPluginFactory *>(actionLoader.instance()),
          "the action module does not export a KPluginFactory");

  auto *plugin = qobject_cast<KPluginFactory *>(actionLoader.instance())
                     ->create<KAbstractFileItemActionPlugin>(&application);
  require(plugin, "cannot instantiate the file action");
  checkSelection(plugin);

  QPluginLoader overlayLoader(QString::fromLocal8Bit(argv[2]));
  checkOverlay(overlayLoader);
  return 0;
}
