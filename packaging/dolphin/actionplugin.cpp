#include "cirroveclient.h"

#include <KAbstractFileItemActionPlugin>
#include <KFileItem>
#include <KFileItemListProperties>
#include <KLocalizedString>
#include <KPluginFactory>
#include <QAction>
#include <QClipboard>
#include <QComboBox>
#include <QDateTime>
#include <QDesktopServices>
#include <QDialog>
#include <QDialogButtonBox>
#include <QFormLayout>
#include <QGuiApplication>
#include <QHBoxLayout>
#include <QIcon>
#include <QJsonArray>
#include <QLabel>
#include <QLineEdit>
#include <QPointer>
#include <QPushButton>
#include <QTimeZone>
#include <QVBoxLayout>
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
      if (reply) {
        const auto caps =
            reply->value(QStringLiteral("capabilities")).toObject();
        if (caps.value(QStringLiteral("item-web-url")).toInt() == 1) {
          result.append(browserAction(identity, selection.first().relative,
                                      parentWidget));
        }
        if (caps.value(QStringLiteral("item-sharing")).toInt() == 1) {
          result.append(sharingAction(identity, selection.first().relative,
                                      parentWidget));
        }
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

  static QString sharingSummaryText(const QString &audience,
                                    const QString &access,
                                    const QString &expiresRaw) {
    QString base;
    if (audience == QLatin1String("organization")) {
      base = access == QLatin1String("edit")
                 ? i18n("People signed in to your organization will be able to "
                        "edit this item with this link.")
                 : i18n("People signed in to your organization will be able to "
                        "view this item with this link.");
    } else {
      base = access == QLatin1String("edit")
                 ? i18n("Anyone with this link will be able to edit this item.")
                 : i18n("Anyone with this link will be able to view this item.");
    }
    const auto trimmed = expiresRaw.trimmed();
    if (trimmed.isEmpty()) {
      return base + QLatin1Char(' ') + i18n("No expiration date.");
    }
    return base + QLatin1Char(' ') + i18n("Expires on") + QLatin1Char(' ') +
           trimmed + QLatin1Char('.');
  }

  void presentSharingDialog(const QJsonObject &identity,
                            const QString &relative,
                            const SharingInquiry &inquiry,
                            QWidget *parentWidget) {
    const auto provider =
        identity.value(QStringLiteral("provider")).toString();
    const auto label = identity.value(QStringLiteral("label")).toString();

    auto *dialog = new QDialog(parentWidget);
    dialog->setAttribute(Qt::WA_DeleteOnClose);
    dialog->setModal(true);
    dialog->setWindowTitle(i18n("Manage Sharing"));
    dialog->setMinimumWidth(460);

    auto *layout = new QVBoxLayout(dialog);
    const auto displayTitle = inquiry.itemName.isEmpty()
                                  ? relative.section(QLatin1Char('/'), -1)
                                  : inquiry.itemName;
    auto *titleLabel = new QLabel(displayTitle, dialog);
    auto font = titleLabel->font();
    font.setBold(true);
    titleLabel->setFont(font);
    titleLabel->setWordWrap(true);
    layout->addWidget(titleLabel);

    auto *accountLabel =
        new QLabel(label + QStringLiteral(" · ") + provider, dialog);
    layout->addWidget(accountLabel);

    auto *openBrowserBtn =
        new QPushButton(i18n("Open Sharing in Browser"), dialog);
    openBrowserBtn->setObjectName(QStringLiteral("openBrowserButton"));
    const QUrl pageUrl = inquiry.pageUrl;
    connect(openBrowserBtn, &QPushButton::clicked, dialog,
            [this, pageUrl] {
              if (!QDesktopServices::openUrl(pageUrl)) {
                Q_EMIT error(i18n("Could not open the browser."));
              }
            });
    layout->addWidget(openBrowserBtn);

    if (!inquiry.native.has_value()) {
      const auto text =
          inquiry.restriction.isEmpty()
              ? i18n("Sharing links cannot be created here. Open this item in "
                     "the browser to manage sharing.")
              : inquiry.restriction;
      auto *restrictionLabel = new QLabel(text, dialog);
      restrictionLabel->setWordWrap(true);
      layout->addWidget(restrictionLabel);
    } else {
      const auto native = *inquiry.native;
      auto *form = new QFormLayout();

      auto *audienceCombo = new QComboBox(dialog);
      audienceCombo->setObjectName(QStringLiteral("audienceCombo"));
      for (const auto &aud : native.audiences) {
        const auto text = aud == QLatin1String("organization")
                              ? i18n("People in your organization")
                              : i18n("Anyone with the link");
        audienceCombo->addItem(text, aud);
      }
      form->addRow(i18n("Audience"), audienceCombo);

      auto *accessCombo = new QComboBox(dialog);
      accessCombo->setObjectName(QStringLiteral("accessCombo"));
      for (const auto &acc : native.accessLevels) {
        const auto text =
            acc == QLatin1String("edit") ? i18n("Can edit") : i18n("Can view");
        accessCombo->addItem(text, acc);
      }
      form->addRow(i18n("Access"), accessCombo);

      auto *expirationEdit = new QLineEdit(dialog);
      expirationEdit->setObjectName(QStringLiteral("expirationEdit"));
      expirationEdit->setPlaceholderText(QStringLiteral("YYYY-MM-DD"));
      if (native.supportsExpiration) {
        form->addRow(i18n("Expiration date (YYYY-MM-DD)"), expirationEdit);
      } else {
        expirationEdit->setVisible(false);
      }
      layout->addLayout(form);

      if (native.supportsExpiration) {
        const QString hintText =
            native.expirationRequired
                ? i18n("An expiration date is required by server policy.")
                : i18n("Optional future UTC date in YYYY-MM-DD format.");
        auto *hintLabel = new QLabel(hintText, dialog);
        hintLabel->setWordWrap(true);
        layout->addWidget(hintLabel);
      }

      auto *summaryLabel = new QLabel(dialog);
      summaryLabel->setWordWrap(true);
      layout->addWidget(summaryLabel);

      auto *statusLabel = new QLabel(dialog);
      statusLabel->setWordWrap(true);
      statusLabel->setVisible(false);
      layout->addWidget(statusLabel);

      const auto refreshSummary = [audienceCombo, accessCombo, expirationEdit,
                                   summaryLabel,
                                   supportsExp = native.supportsExpiration] {
        const auto aud = audienceCombo->currentData().toString();
        const auto acc = accessCombo->currentData().toString();
        const auto exp = supportsExp ? expirationEdit->text() : QString();
        summaryLabel->setText(sharingSummaryText(aud, acc, exp));
      };
      connect(audienceCombo, &QComboBox::currentIndexChanged, dialog,
              [refreshSummary](int) { refreshSummary(); });
      connect(accessCombo, &QComboBox::currentIndexChanged, dialog,
              [refreshSummary](int) { refreshSummary(); });
      connect(expirationEdit, &QLineEdit::textChanged, dialog,
              [refreshSummary, statusLabel](const QString &) {
                statusLabel->setVisible(false);
                refreshSummary();
              });
      refreshSummary();

      auto *createBtn = new QPushButton(i18n("Create Sharing Link"), dialog);
      createBtn->setObjectName(QStringLiteral("createShareLinkButton"));
      layout->addWidget(createBtn);

      auto *createdWidget = new QWidget(dialog);
      createdWidget->setVisible(false);
      auto *createdLayout = new QVBoxLayout(createdWidget);
      createdLayout->setContentsMargins(0, 4, 0, 0);
      auto *createdSummaryLabel = new QLabel(createdWidget);
      createdSummaryLabel->setObjectName(QStringLiteral("createdSummaryLabel"));
      createdSummaryLabel->setWordWrap(true);
      createdLayout->addWidget(createdSummaryLabel);
      auto *createdEdit = new QLineEdit(createdWidget);
      createdEdit->setObjectName(QStringLiteral("createdLinkEdit"));
      createdEdit->setReadOnly(true);
      createdLayout->addWidget(createdEdit);

      auto *createdButtons = new QHBoxLayout();
      auto *copyBtn = new QPushButton(i18n("Copy Link"), createdWidget);
      copyBtn->setObjectName(QStringLiteral("copyLinkButton"));
      auto *openLinkBtn = new QPushButton(i18n("Open Link"), createdWidget);
      openLinkBtn->setObjectName(QStringLiteral("openLinkButton"));
      createdButtons->addWidget(copyBtn);
      createdButtons->addWidget(openLinkBtn);
      createdLayout->addLayout(createdButtons);
      layout->addWidget(createdWidget);

      const auto clearCreated = [createdWidget, createdEdit,
                                 createdSummaryLabel] {
        createdSummaryLabel->clear();
        createdEdit->clear();
        createdWidget->setVisible(false);
      };
      const auto setControlsEnabled =
          [audienceCombo, accessCombo, expirationEdit, createBtn](bool enabled) {
            audienceCombo->setEnabled(enabled);
            accessCombo->setEnabled(enabled);
            expirationEdit->setEnabled(enabled);
            createBtn->setEnabled(enabled);
          };

      connect(audienceCombo, &QComboBox::currentIndexChanged, dialog,
              [clearCreated, statusLabel](int) {
                clearCreated();
                statusLabel->setVisible(false);
              });
      connect(accessCombo, &QComboBox::currentIndexChanged, dialog,
              [clearCreated, statusLabel](int) {
                clearCreated();
                statusLabel->setVisible(false);
              });
      connect(expirationEdit, &QLineEdit::textChanged, dialog,
              [clearCreated](const QString &) { clearCreated(); });

      connect(copyBtn, &QPushButton::clicked, dialog, [createdEdit] {
        if (!createdEdit->text().isEmpty()) {
          QGuiApplication::clipboard()->setText(createdEdit->text());
        }
      });
      connect(openLinkBtn, &QPushButton::clicked, dialog,
              [this, createdEdit, provider, pinnedServer = inquiry.server] {
                const auto verified = trustedSharingUrl(
                    createdEdit->text(), provider, pinnedServer);
                if (!verified || !QDesktopServices::openUrl(*verified)) {
                  Q_EMIT error(i18n("Could not open the browser."));
                }
              });

      connect(
          createBtn, &QPushButton::clicked, dialog,
          [dialog, identity, relative, native, provider,
           pinnedServer = inquiry.server, audienceCombo, accessCombo,
           expirationEdit, statusLabel, createdWidget, createdEdit,
           createdSummaryLabel, clearCreated, setControlsEnabled] {
            clearCreated();
            QString normalizedExp;
            if (native.supportsExpiration) {
              const auto utcToday =
                  QDateTime::currentDateTimeUtc().date();
              const auto err = validateShareExpiration(
                  expirationEdit->text(), native.supportsExpiration,
                  native.expirationRequired, native.maxExpirationDays, utcToday,
                  &normalizedExp);
              if (err.has_value()) {
                statusLabel->setText(
                    *err == QLatin1String("required")
                        ? i18n("An expiration date is required by server "
                               "policy.")
                        : i18n("Enter a valid future UTC expiration date as "
                               "YYYY-MM-DD."));
                statusLabel->setVisible(true);
                return;
              }
            }
            const auto aud = audienceCombo->currentData().toString();
            const auto acc = accessCombo->currentData().toString();
            const auto submittedSummary =
                sharingSummaryText(aud, acc, normalizedExp);
            const auto body = createShareLinkBody(
                identity, relative, native.confirmation, aud, acc,
                normalizedExp);
            if (!controlRequestFits(QStringLiteral("create-share-link"),
                                    body)) {
              statusLabel->setText(i18n("The selected path is too long for a "
                                        "Cirrove sharing request."));
              statusLabel->setVisible(true);
              return;
            }
            statusLabel->setVisible(false);
            setControlsEnabled(false);

            QPointer<QDialog> liveDialog(dialog);
            requestAsync(
                dialog, QStringLiteral("create-share-link"), body,
                [liveDialog, provider, pinnedServer, submittedSummary,
                 statusLabel, createdWidget, createdEdit, createdSummaryLabel,
                 clearCreated,
                 setControlsEnabled](std::optional<QJsonObject> response) {
                  if (!liveDialog) {
                    return;
                  }
                  setControlsEnabled(true);
                  if (!response) {
                    clearCreated();
                    statusLabel->setText(
                        i18n("Cirrove service is not reachable"));
                    statusLabel->setVisible(true);
                    return;
                  }
                  if (response->contains(QStringLiteral("refusal"))) {
                    clearCreated();
                    const auto refusal =
                        response->value(QStringLiteral("refusal")).toString();
                    statusLabel->setText(
                        refusal.isEmpty()
                            ? i18n("Cirrove could not create the sharing link.")
                            : refusal);
                    statusLabel->setVisible(true);
                    return;
                  }
                  const auto verified = verifyCreatedShareReply(
                      *response, provider, pinnedServer);
                  if (!verified) {
                    clearCreated();
                    statusLabel->setText(
                        i18n("Cirrove could not create the sharing link."));
                    statusLabel->setVisible(true);
                    return;
                  }
                  const auto encoded =
                      verified->toString(QUrl::FullyEncoded);
                  createdSummaryLabel->setText(submittedSummary);
                  createdEdit->setText(encoded);
                  createdWidget->setVisible(true);
                },
                11000);
          });
    }

    auto *buttons =
        new QDialogButtonBox(QDialogButtonBox::Close, dialog);
    connect(buttons, &QDialogButtonBox::rejected, dialog, &QDialog::reject);
    layout->addWidget(buttons);

    dialog->show();
  }

  QAction *sharingAction(const QJsonObject &identity, const QString &relative,
                         QWidget *parentWidget) {
    auto *action =
        new QAction(icon(), i18n("Manage Sharing…"), parentWidget);
    QPointer<QWidget> liveParent(parentWidget);
    connect(action, &QAction::triggered, this,
            [this, identity, relative, liveParent] {
              const QJsonObject body{{QStringLiteral("selection"), identity},
                                     {QStringLiteral("path"), relative}};
              if (!controlRequestFits(QStringLiteral("item-sharing"), body)) {
                Q_EMIT error(i18n("The selected path is too long for a "
                                  "Cirrove sharing request."));
                return;
              }
              requestAsync(
                  this, QStringLiteral("item-sharing"), body,
                  [this, identity, relative,
                   liveParent](std::optional<QJsonObject> response) {
                    if (!response) {
                      Q_EMIT error(i18n("Cirrove service is not reachable"));
                      return;
                    }
                    if (response->value(QStringLiteral("code")).toString() ==
                        QLatin1String("pending_upload")) {
                      Q_EMIT error(
                          i18n("This item has not been uploaded to the cloud "
                               "yet. Try again after the upload."));
                      return;
                    }
                    const auto parsed = parseSharingReply(
                        *response,
                        identity.value(QStringLiteral("provider")).toString());
                    if (!parsed) {
                      Q_EMIT error(
                          i18n("Cirrove could not open sharing for this item."));
                      return;
                    }
                    presentSharingDialog(identity, relative, *parsed,
                                         liveParent.data());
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
