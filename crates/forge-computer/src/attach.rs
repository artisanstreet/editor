use crate::driver::{Driver, OpenDriverError};
use desktop_service::{
    ipc::{
        Attachment, BrokerEvent, BrokerRefusal, BrokerReply, BrokerRequest, ForgeMessage,
        HandshakeError, HelperRole, ReceiveError, SendError, Withdrawal, greet, open_link, receive,
        send,
    },
    platform::Connector,
};
use std::time::Duration;
use tokio::time::timeout;

const START: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
pub enum AttachError {
    #[error("connect to the desktop service")]
    Connect(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("greet the desktop service")]
    Greet(#[from] HandshakeError),
    #[error("send to the desktop service")]
    Send(#[from] SendError),
    #[error("receive from the desktop service")]
    Receive(#[from] ReceiveError),
    #[error("the desktop service refused a helper for agents")]
    Refused(#[from] BrokerRefusal),
    #[error("the desktop service has no desktop for agents: {0:?}")]
    Withdrawn(Withdrawal),
    #[error("start the computer use helper")]
    Open(#[from] OpenDriverError),
    #[error("the computer use helper did not start in time")]
    Late(#[source] tokio::time::error::Elapsed),
}

pub trait Source: Send + Sync + 'static {
    fn open(&self) -> impl Future<Output = Result<Driver, AttachError>> + Send;
}

#[derive(Debug)]
pub struct Service<C>(pub C);

impl<C: Connector> Service<C> {
    async fn attach(&self) -> Result<Driver, AttachError> {
        let connect = |error| AttachError::Connect(Box::new(error));
        let mut broker = self.0.connect().await.map_err(connect)?;
        greet(&mut broker).await?;
        let role = HelperRole::Agent;
        send(&mut broker, &BrokerRequest::Attach { role }).await?;
        let Attachment {
            endpoint, ticket, ..
        } = loop {
            match receive(&mut broker).await? {
                ForgeMessage::Event(BrokerEvent::Attached(attachment)) => break attachment,
                ForgeMessage::Event(BrokerEvent::Withdrawn { reason, .. }) => {
                    return Err(AttachError::Withdrawn(reason));
                }
                ForgeMessage::Reply(BrokerReply::Refused(refusal)) => return Err(refusal.into()),
                ForgeMessage::Event(BrokerEvent::Access(_) | BrokerEvent::SessionChanged(_))
                | ForgeMessage::Reply(BrokerReply::Leased(_) | BrokerReply::Done) => {}
            }
        };
        let mut link = self.0.link(&endpoint).await.map_err(connect)?;
        open_link(&mut link, &ticket).await?;
        Ok(Driver::open(link, broker).await?)
    }
}

impl<C: Connector> Source for Service<C> {
    async fn open(&self) -> Result<Driver, AttachError> {
        timeout(START, self.attach())
            .await
            .map_err(AttachError::Late)?
    }
}
