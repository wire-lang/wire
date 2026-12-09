// UartTx::<8>  (src/root.wire)
`timescale 1ns / 1ns
module UartTx__W_8 (
    input wire clk,
    input wire rst,
    input wire src_valid,
    input wire [7:0] src_data,
    input wire [15:0] prescale,
    output wire src_ready,
    output wire txd,
    output wire busy
);
    localparam [1:0] TxState_Idle = 2'd0;
    localparam [1:0] TxState_Data = 2'd1;
    localparam [1:0] TxState_Stop = 2'd2;
    reg [4:0] state;
    initial state = 5'd0;
    reg [18:0] timer;
    initial timer = 19'd0;
    reg ready;
    initial ready = 1'b0;
    reg line;
    initial line = 1'b1;
    reg sending;
    initial sending = 1'b0;
    reg [7:0] shift;
    initial shift = 8'd0;
    wire state_t0 = timer != 19'd0;
    wire [1:0] state_tag = state[4:3];
    wire state_is_Idle = state_tag == TxState_Idle;
    wire [18:0] timer_t0 = {prescale, 3'd0};
    wire [18:0] timer_t1 = timer_t0 - 19'd1;
    wire [2:0] state_t1 = state[2:0];
    wire state_is_Data = state_tag == TxState_Data;
    wire [4:0] state_t2 = state_t1 == 3'd7 ? {TxState_Stop, 3'd0} : {TxState_Data, state_t1 + 3'd1};
    wire [18:0] timer_t2 = state_is_Data ? timer_t1 : timer_t0;
    wire [7:0] shift_t0 = state_is_Data ? shift >> 1 : shift;
    wire [4:0] state_t3 = state_is_Data ? state_t2 : {TxState_Idle, 3'd0};
    wire [18:0] timer_t3 = state_is_Idle ? (src_valid ? timer_t1 : timer) : timer_t2;
    wire [7:0] shift_t1 = state_is_Idle ? (src_valid ? src_data : shift) : shift_t0;
    wire line_t0 = state_is_Idle ? (src_valid ? 1'b0 : line) : state_is_Data ? shift[0] : 1'b1;
    wire [4:0] state_t4 = state_is_Idle ? (src_valid ? {TxState_Data, 3'd0} : state) : state_t3;
    wire [18:0] timer_t4 = state_t0 ? timer - 19'd1 : timer_t3;
    wire [7:0] shift_t2 = state_t0 ? shift : shift_t1;
    wire line_t1 = state_t0 ? line : line_t0;
    wire [4:0] state_t5 = state_t0 ? state : state_t4;
    always @(posedge clk) begin
        if (rst) begin
            state <= 5'd0;
            timer <= 19'd0;
            ready <= 1'b0;
            line <= 1'b1;
            sending <= 1'b0;
        end else begin
            state <= state_t5;
            timer <= timer_t4;
            ready <= state_t0 ? 1'b0 : state_is_Idle ? (src_valid ? ~ready : 1'b1) : ready;
            line <= line_t1;
            sending <= state_t0 ? sending : state_is_Idle ? (src_valid ? 1'b1 : 1'b0) : sending;
        end
    end
    always @(posedge clk) begin
        shift <= shift_t2;
    end
    assign src_ready = ready;
    assign txd = line;
    assign busy = sending;
endmodule
