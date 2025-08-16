use clap::Parser;
use futures_util::{SinkExt, StreamExt};
use log::{error, info, warn};
use prost::Message;
use tokio_tungstenite::MaybeTlsStream;

use crate::base_backend::{MotorStatus, api_up};

use r2r::QosProfile;
use r2r::geometry_msgs::msg::Twist;
use std::error::Error;

pub mod base_backend {
    include!(concat!(env!("OUT_DIR"), "/_.rs"));
}

#[derive(Parser)]
struct Args {
    #[arg(help = "WebSocket URL to connect to (e.g. ws://localhost:8439)")]
    url: String,
}

#[tokio::main]
async fn main() {
    env_logger::Builder::from_env(
        env_logger::Env::default().filter_or(env_logger::DEFAULT_FILTER_ENV, "info"),
    )
    .init();
    let args = Args::parse();
    let res = tokio_tungstenite::connect_async(&args.url).await;
    let ws_stream = match res {
        Ok((ws, _)) => ws,
        Err(e) => {
            error!("Error during websocket handshake: {}", e);
            return;
        }
    };
    info!("Connected to: {}", args.url);
    match ws_stream.get_ref() {
        MaybeTlsStream::Plain(stream) => {
            stream.set_nodelay(true).unwrap();
        }
        _ => warn!("set_nodelay not implemented for TLS streams"),
    }
    let (mut ws_sink, mut ws_stream) = ws_stream.split();
    let (tx, rx) = tokio::sync::watch::channel::<Option<Twist>>(None);

    let ctx = r2r::Context::create().expect("Failed to create ROS 2 context");
    let mut node = r2r::Node::create(ctx, "FK", "").expect("Failed to create ROS 2 node");

    let mut subscriber = node
        .subscribe::<Twist>("/cmd_vel", QosProfile::default())
        .expect("Failed to create subscriber");

    tokio::spawn(async move {
        let tx = tx;
        while let Some(msg) = subscriber.next().await {
            println!("linear: {:?}, angular: {:?}", msg.linear, msg.angular);
            let _ = tx.send(Some(msg));
        }
    });

    tokio::spawn(async move {
        let rx = rx;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            let twist = rx.borrow().clone().unwrap_or_else(|| Twist {
                linear: r2r::geometry_msgs::msg::Vector3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
                angular: r2r::geometry_msgs::msg::Vector3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
            });
            let enable_message = base_backend::ApiDown {
                down: Some(base_backend::api_down::Down::BaseCommand(
                    base_backend::BaseCommand {
                        command: Some(base_backend::base_command::Command::ApiControlInitialize(
                            true,
                        )),
                    },
                )),
            };
            let move_message = base_backend::ApiDown {
                down: Some(base_backend::api_down::Down::BaseCommand(
                    base_backend::BaseCommand {
                        command: Some(base_backend::base_command::Command::SimpleMoveCommand(
                            base_backend::SimpleBaseMoveCommand {
                                command: Some(
                                    base_backend::simple_base_move_command::Command::XyzSpeed(
                                        base_backend::XyzSpeed {
                                            speed_x: twist.linear.x as f32,
                                            speed_y: twist.linear.y as f32,
                                            speed_z: twist.angular.z as f32,
                                        },
                                    ),
                                ),
                            },
                        )),
                    },
                )),
            };

            let enable_bytes = enable_message.encode_to_vec();
            let move_bytes = move_message.encode_to_vec();

            if let Err(e) = ws_sink
                .send(tungstenite::Message::Binary(enable_bytes.into()))
                .await
            {
                error!("Failed to send enable message: {}", e);
                break;
            }

            if let Err(e) = ws_sink
                .send(tungstenite::Message::Binary(move_bytes.into()))
                .await
            {
                error!("Failed to send move message: {}", e);
                break;
            }
        }
    });

    loop {
        node.spin_once(std::time::Duration::from_millis(100));
    }
}
