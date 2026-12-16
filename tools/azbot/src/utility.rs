use crate::{
    buckets::{select, wait_for, wait_for_spawn},
    ride::interact,
    sleep::click,
};
use azalea::{
    BlockPos,
    ecs::query::With,
    entity::metadata::{Cow, CustomName},
    prelude::*,
};

pub(super) async fn handle(bot: Client, event: Event) -> eyre::Result<()> {
    match event {
        Event::Init => {
            if let Err(error) = check(&bot).await {
                eprintln!("Utility item test failed: {error:#}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        Event::Death(_) | Event::Disconnect(_) | Event::ConnectionFailed(_) => {
            eprintln!("Utility item test interrupted: {event:?}");
            std::process::exit(1);
        }
        _ => {}
    }
    Ok(())
}

async fn check(bot: &Client) -> eyre::Result<()> {
    wait_for_spawn(bot).await?;
    bot.write_command_packet("gamerule spawn_mobs false");
    bot.write_command_packet("tp @s 40.5 -60 0.5");
    wait_for(bot, "waiting for teleport", || Ok(bot.position()?.x > 40.)).await?;
    bot.write_command_packet("give @s cow_spawn_egg");
    let egg = select(bot, "minecraft:cow_spawn_egg").await?;
    click(bot, BlockPos::new(42, -61, 0), 1);
    let cow = || bot.nearest_entity_by::<(), With<Cow>>(|_| true);
    wait_for(bot, "egg did not spawn a cow", || {
        Ok(!bot.menu()?.slots()[egg].is_present() && cow()?.is_some())
    })
    .await?;
    bot.write_command_packet("give @s name_tag[custom_name='Pip']");
    let tag = select(bot, "minecraft:name_tag").await?;
    let target = cow()?.ok_or_else(|| eyre::eyre!("cow disappeared"))?;
    interact(bot, &target)?;
    wait_for(bot, "cow did not take the name tag", || {
        Ok(!bot.menu()?.slots()[tag].is_present()
            && target
                .component::<CustomName>()?
                .0
                .as_ref()
                .is_some_and(|name| name.to_string() == "Pip"))
    })
    .await?;
    println!("Spawned and named a cow in survival");
    Ok(())
}
