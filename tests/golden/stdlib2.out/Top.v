// Top  (stdlib2.wire)
`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire go,
    input wire words_ready,
    output wire words_valid,
    output wire [7:0] words_data,
    output wire [3:0] ticks,
    output wire started
);
    reg [3:0] n;
    initial n = 4'd0;
    wire source_out_valid;
    wire [7:0] source_out_data;
    wire Skid_0_src_ready;
    wire Fifo_0_src_ready;
    wire Fifo_0_dst_valid;
    wire [7:0] Fifo_0_dst_data;
    Fifo__T_u8__DEPTH_3__D_Sys Fifo_0 (
        .clk(clk),
        .rst(rst),
        .src_valid(source_out_valid),
        .src_data(source_out_data),
        .dst_ready(Skid_0_src_ready),
        .src_ready(Fifo_0_src_ready),
        .dst_valid(Fifo_0_dst_valid),
        .dst_data(Fifo_0_dst_data)
    );
    wire AsyncFifo_0_src_ready;
    wire Skid_0_dst_valid;
    wire [7:0] Skid_0_dst_data;
    Skid__T_u8__D_Sys Skid_0 (
        .clk(clk),
        .rst(rst),
        .src_valid(Fifo_0_dst_valid),
        .src_data(Fifo_0_dst_data),
        .dst_ready(AsyncFifo_0_src_ready),
        .src_ready(Skid_0_src_ready),
        .dst_valid(Skid_0_dst_valid),
        .dst_data(Skid_0_dst_data)
    );
    wire AsyncFifo_0_dst_valid;
    wire [7:0] AsyncFifo_0_dst_data;
    AsyncFifo__T_u8__DEPTH_4__W_Sys__R_Pix AsyncFifo_0 (
        .clk(clk),
        .rst(rst),
        .pclk(pclk),
        .prst(prst),
        .src_valid(Skid_0_dst_valid),
        .src_data(Skid_0_dst_data),
        .dst_ready(words_ready),
        .src_ready(AsyncFifo_0_src_ready),
        .dst_valid(AsyncFifo_0_dst_valid),
        .dst_data(AsyncFifo_0_dst_data)
    );
    wire [3:0] GrayCount_0_y;
    GrayCount__W_4__S_Sys__D_Pix GrayCount_0 (
        .clk(clk),
        .rst(rst),
        .pclk(pclk),
        .prst(prst),
        .x(n),
        .y(GrayCount_0_y)
    );
    wire source_last;
    wire [1:0] sending_t0 = {go, source_last};
    wire sending_y;
    Mealy__S_4Mode__I_t2_bool_bool__O_bool__step_9mode_step__init_x0__D_Sys sending (
        .clk(clk),
        .rst(rst),
        .x(sending_t0),
        .y(sending_y)
    );
    Counter source (
        .clk(clk),
        .rst(rst),
        .en(sending_y),
        .out_ready(Fifo_0_src_ready),
        .out_valid(source_out_valid),
        .out_data(source_out_data),
        .last(source_last)
    );
    wire PulseSync_0_t0 = go & (n == 4'd0);
    wire PulseSync_0_y;
    PulseSync__S_Sys__D_Pix PulseSync_0 (
        .clk(clk),
        .rst(rst),
        .pclk(pclk),
        .prst(prst),
        .x(PulseSync_0_t0),
        .y(PulseSync_0_y)
    );
    always @(posedge clk) begin
        if (rst) begin
            n <= 4'd0;
        end else begin
            n <= n + 4'd1;
        end
    end
    assign words_valid = AsyncFifo_0_dst_valid;
    assign words_data = AsyncFifo_0_dst_data;
    assign ticks = GrayCount_0_y;
    assign started = PulseSync_0_y;
endmodule
