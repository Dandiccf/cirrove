#include "cirroveclient.h"

#include <KAbstractFileItemActionPlugin>
#include <KFileItem>
#include <KFileItemListProperties>
#include <KLocalizedString>
#include <KPluginFactory>
#include <QAction>
#include <QDesktopServices>
#include <QIcon>
#include <QJsonArray>
#include <QWidget>
#include <algorithm>

using namespace CirroveDolphin;

class CirroveFileItemActionPlugin final : public KAbstractFileItemActionPlugin {
  Q_OBJECT

public:
  explicit CirroveFileItemActionPlugin(QObject *parent, const QVariantList &)
      : KAbstractFileItemActionPlugin(parent) {}

  QList<QAction *> actions(const KFileItemListProperties &properties,
                           QWidget *parentWidget) override {
    const auto status = requestSync(QStringLiteral("status"));
    if (!status) {
      return {};
    }
    const auto mounts = mountsFromStatus(*status);
    QList<Selection> selection;
    QJsonObject identity;
    for (const auto &item : properties.items()) {
      if (!item.url().isLocalFile()) {
        return {};
      }
      const auto found = locate(mounts, item.url().toLocalFile());
      if (!found || found->relative.isEmpty() || found->identity.isEmpty() ||
          (!selection.isEmpty() && found->identity != identity)) {
        return {};
      }
      identity = found->identity;
      selection.push_back(Selection{found->relative, item.isDir()});
    }
    if (selection.isEmpty()) {
      return {};
    }

    auto result = offlineActions(identity, selection, parentWidget);
    if (selection.size() == 1 &&
        opensInBrowser(identity.value(QStringLiteral("provider")).toString())) {
      const auto reply = requestSync(QStringLiteral("capabilities"));
      if (reply && reply->value(QStringLiteral("capabilities"))
                           .toObject()
                           .value(QStringLiteral("item-web-url"))
                           .toInt() == 1) {
        result.append(
            browserAction(identity, selection.first().relative, parentWidget));
      }
    }
    return result;
  }

private:
  struct Selection {
    QString relative;
    bool directory;
  };

  static QIcon icon() {
    return QIcon::fromTheme(
        QStringLiteral("io.github.Dandiccf.Cirrove-symbolic"));
  }

  // The provider is only asked after the click, and never while Dolphin waits.
  QAction *browserAction(const QJsonObject &identity, const QString &relative,
                         QWidget *parentWidget) {
    auto *action = new QAction(icon(), i18n("Open in Browser"), parentWidget);
    connect(action, &QAction::triggered, this, [this, identity, relative] {
      // The daemon answers within seven seconds. Wait a little longer, so its
      // reason arrives instead of a timeout.
      requestAsync(
          this, QStringLiteral("item-web-url"),
          {{QStringLiteral("selection"), identity},
           {QStringLiteral("path"), relative}},
          [this,
           provider = identity.value(QStringLiteral("provider")).toString()](
              std::optional<QJsonObject> response) {
            if (!response) {
              Q_EMIT error(i18n("Cirrove service is not reachable"));
              return;
            }
            if (response->value(QStringLiteral("code")).toString() ==
                QLatin1String("pending_upload")) {
              Q_EMIT error(i18n("This item has not been uploaded to the cloud "
                                "yet. Try again after the upload."));
              return;
            }
            const auto url =
                response->contains(QStringLiteral("refusal"))
                    ? std::nullopt
                    : trustedBrowserUrl(
                          response->value(QStringLiteral("url")).toString(),
                          provider,
                          response->value(QStringLiteral("server")).toString());
            if (!url || !QDesktopServices::openUrl(*url)) {
              Q_EMIT error(
                  i18n("Cirrove could not open this item in the browser."));
            }
          },
          9000);
    });
    return action;
  }

  QList<QAction *> offlineActions(const QJsonObject &identity,
                                  const QList<Selection> &selection,
                                  QWidget *parentWidget) {
    QJsonArray paths;
    for (const auto &item : selection) {
      paths.append(item.relative);
    }
    const auto reply = requestSync(QStringLiteral("paths-selected"),
                                   {{QStringLiteral("selection"), identity},
                                    {QStringLiteral("paths"), paths}});
    if (!reply) {
      return {};
    }
    const auto states = statesFromReply(*reply);
    if (states.size() != selection.size())
      return {};
    for (qsizetype i = 0; i < states.size(); ++i) {
      if (!states[i].refusal.isEmpty() ||
          states[i].path != selection[i].relative)
        return {};
    }
    const bool unpin = shouldUnpin(states);
    const bool foldersOnly =
        std::all_of(selection.cbegin(), selection.cend(),
                    [](const Selection &item) { return item.directory; });
    QString text;
    if (unpin) {
      text = i18n("Stop keeping offline");
    } else if (foldersOnly && selection.size() == 1) {
      text = i18n("Keep folder offline");
    } else if (foldersOnly) {
      text = i18n("Keep folders offline");
    } else {
      text = i18n("Keep offline");
    }

    auto makeAction = [&](const QString &caption, bool stop) {
      auto *action = new QAction(icon(), caption, parentWidget);
      connect(
          action, &QAction::triggered, this, [this, identity, selection, stop] {
            for (const auto &item : selection) {
              const auto verb = stop ? QStringLiteral("unpin-selected")
                                     : QStringLiteral("pin-selected");
              requestAsync(
                  this, verb, pinBody(identity, item.relative, item.directory),
                  [this](std::optional<QJsonObject> response) {
                    if (!response) {
                      Q_EMIT error(i18n("Cirrove service is not reachable"));
                      return;
                    }
                    const auto refusal =
                        response->value(QStringLiteral("refusal")).toString();
                    if (!refusal.isEmpty()) {
                      Q_EMIT error(i18n(
                          "Cirrove could not change offline availability"));
                    }
                  });
            }
          });
      return action;
    };
    QList<QAction *> actions;
    if (unpin && states.size() == 1 && !selection.first().directory &&
        states.first().kind == QStringLiteral("file") &&
        states.first().cachedOnly) {
      actions.append(makeAction(i18n("Keep current version offline"), false));
    }
    actions.append(makeAction(text, unpin));
    return actions;
  }
};

K_PLUGIN_CLASS_WITH_JSON(CirroveFileItemActionPlugin,
                         "cirrovefileitemaction.json")

#include "actionplugin.moc"
