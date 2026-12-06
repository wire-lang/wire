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
    reg [4:0] state;
    initial state = 5'd0;
    reg [18:0] timer;
    initial timer = 19'd0;
    reg ready;
    initial ready = 1'd0;
    reg line;
    initial line = 1'd1;
    reg sending;
    initial sending = 1'd0;
    reg [7:0] shift;
    initial shift = 8'd0;
    wire _t3 = ready;
    wire _t4 = line;
    wire _t5 = sending;
    wire _t14 = timer != 19'd0;
    wire [18:0] _t17 = timer - 19'd1;
    wire [1:0] _t18 = state[4:3];
    wire _t20 = _t18 == 2'd0;
    wire _t23 = ~ready;
    wire [18:0] _t27 = {prescale, 3'd0};
    wire [18:0] _t29 = _t27 - 19'd1;
    wire [4:0] _t32 = {2'd1, 3'd0};
    wire _t33 = src_valid ? _t23 : 1'd1;
    wire [18:0] _t34 = src_valid ? _t29 : timer;
    wire _t35 = src_valid ? 1'd1 : 1'd0;
    wire [7:0] _t36 = src_valid ? src_data : shift;
    wire _t37 = src_valid ? 1'd0 : line;
    wire [4:0] _t38 = src_valid ? _t32 : state;
    wire [2:0] _t39 = state[2:0];
    wire [1:0] _t40 = state[4:3];
    wire _t42 = _t40 == 2'd1;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [2:0] _t43 = state[2:0];
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t44 = shift[0];
    wire [7:0] _t46 = shift >> 1'd1;
    wire [18:0] _t48 = {prescale, 3'd0};
    wire [18:0] _t50 = _t48 - 19'd1;
    wire _t52 = _t39 == 3'd7;
    wire [4:0] _t55 = {2'd2, 3'd0};
    wire [2:0] _t57 = _t39 + 3'd1;
    wire [4:0] _t59 = {2'd1, _t57};
    wire [4:0] _t60 = _t52 ? _t55 : _t59;
    wire [18:0] _t63 = {prescale, 3'd0};
    wire [4:0] _t66 = {2'd0, 3'd0};
    wire [18:0] _t67 = _t42 ? _t50 : _t63;
    wire [7:0] _t68 = _t42 ? _t46 : shift;
    wire _t69 = _t42 ? _t44 : 1'd1;
    wire [4:0] _t70 = _t42 ? _t60 : _t66;
    wire _t71 = _t20 ? _t33 : ready;
    wire [18:0] _t72 = _t20 ? _t34 : _t67;
    wire _t73 = _t20 ? _t35 : sending;
    wire [7:0] _t74 = _t20 ? _t36 : _t68;
    wire _t75 = _t20 ? _t37 : _t69;
    wire [4:0] _t76 = _t20 ? _t38 : _t70;
    wire _t77 = _t14 ? 1'd0 : _t71;
    wire [18:0] _t78 = _t14 ? _t17 : _t72;
    wire _t79 = _t14 ? sending : _t73;
    wire [7:0] _t80 = _t14 ? shift : _t74;
    wire _t81 = _t14 ? line : _t75;
    wire [4:0] _t82 = _t14 ? state : _t76;
    always @(posedge clk) begin
        if (rst) begin
            state <= 5'd0;
            timer <= 19'd0;
            ready <= 1'd0;
            line <= 1'd1;
            sending <= 1'd0;
        end else begin
            state <= _t82;
            timer <= _t78;
            ready <= _t77;
            line <= _t81;
            sending <= _t79;
        end
    end
    always @(posedge clk) begin
        shift <= _t80;
    end
    assign src_ready = _t3;
    assign txd = _t4;
    assign busy = _t5;
endmodule
