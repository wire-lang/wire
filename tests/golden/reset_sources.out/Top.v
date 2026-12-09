// Top  (reset_sources.wire)
`timescale 1ns / 1ns
module Top (
    /* verilator lint_off SYNCASYNCNET */
    input wire fclk,
    input wire sclk,
    input wire raw,
    input wire kick,
    output wire [3:0] fast,
    output wire [3:0] slow,
    output wire [3:0] held,
    output wire fast_async,
    output wire slow_async
);
    wire frst;
    wire srst_n;
    reg [1:0] phase;
    initial phase = 2'd0;
    reg [3:0] h;
    initial h = 4'd0;
    Synchronizer__D_Fast__S_Sys__STAGES_2 sync (.fclk(fclk), .raw(raw), .rst(frst));
    Watchdog dog (.sclk(sclk), .kick(kick), .expired(srst_n));
    wire [3:0] f_count;
    wire f_async_reset;
    Count__D_Fast f (.fclk(fclk), .frst(frst), .count(f_count), .async_reset(f_async_reset));
    wire [3:0] s_count;
    wire s_async_reset;
    Count__D_Slow s (.sclk(sclk), .srst_n(srst_n), .count(s_count), .async_reset(s_async_reset));
    wire h_reset = phase[1];
    always @(posedge fclk or posedge frst) begin
        if (frst) begin
            phase <= 2'd0;
        end else begin
            phase <= phase + 2'd1;
        end
    end
    always @(posedge fclk or posedge h_reset) begin
        if (h_reset) begin
            h <= 4'd0;
        end else begin
            h <= h + 4'd1;
        end
    end
    assign fast = f_count;
    assign slow = s_count;
    assign held = h;
    assign fast_async = f_async_reset;
    assign slow_async = s_async_reset;
    /* verilator lint_on SYNCASYNCNET */
endmodule
