`timescale 1ns / 1ns
module SPI_Master_With_Single_CS__SPI_MODE_0__CLKS_PER_HALF_BIT_2__MAX_BYTES_PER_CS_2__CS_INACTIVE_CLKS_1 (
    input wire i_Clk,
    input wire i_Rst_L,
    input wire [1:0] i_TX_Count,
    input wire [7:0] i_TX_Byte,
    input wire i_TX_DV,
    input wire i_SPI_MISO,
    output wire o_TX_Ready,
    output wire [1:0] o_RX_Count,
    output wire o_RX_DV,
    output wire [7:0] o_RX_Byte,
    output wire o_SPI_Clk,
    output wire o_SPI_MOSI,
    output wire o_SPI_CS_n
);
    /* verilator lint_off SYNCASYNCNET */
    localparam [1:0] State_Idle = 2'd0;
    localparam [1:0] State_Transfer = 2'd1;
    localparam [1:0] State_Inactive = 2'd2;
    reg [3:0] state;
    reg cs_n;
    reg [1:0] rx_count;
    wire [1:0] state_tag = state[3:2];
    wire state_is_Idle = state_tag == State_Idle;
    wire state_is_Transfer = state_tag == State_Transfer;
    wire _t14;
    wire [1:0] _t77 = state[1:0];
    wire _t83 = _t77 != 2'd0;
    wire _t15;
    wire [7:0] _t16;
    wire _t17;
    wire _t18;
    wire [3:0] _t31 = i_TX_DV ? {State_Transfer, i_TX_Count - 2'd1} : state;
    wire [1:0] _t40 = _t77 - 2'd1;
    wire [3:0] _t49 = _t83 ? (i_TX_DV ? {State_Transfer, _t40} : state) : {State_Inactive, 2'd1};
    wire [3:0] _t51 = _t14 ? _t49 : state;
    wire _t63 = state_is_Transfer ? (_t14 ? (_t83 ? cs_n : 1'b1) : cs_n) : cs_n;
    wire [3:0] _t64 = state_is_Transfer ? _t51 : _t83 ? {State_Inactive, _t40} : {State_Idle, 2'd0};
    wire _t65 = state_is_Idle ? (i_TX_DV ? 1'b0 : cs_n) : _t63;
    wire [3:0] _t66 = state_is_Idle ? _t31 : _t64;
    always @(posedge i_Clk or negedge i_Rst_L) begin
        if (!i_Rst_L) begin
            state <= 4'd0;
            cs_n <= 1'b1;
        end else begin
            state <= _t66;
            cs_n <= _t65;
        end
    end
    always @(posedge i_Clk) begin
        rx_count <= cs_n ? 2'd0 : _t15 ? rx_count + 2'd1 : rx_count;
    end
    SPI_Master__SPI_MODE_0__CLKS_PER_HALF_BIT_2 master (.i_Clk(i_Clk), .i_Rst_L(i_Rst_L), .i_TX_Byte(i_TX_Byte), .i_TX_DV(i_TX_DV), .i_SPI_MISO(i_SPI_MISO), .o_TX_Ready(_t14), .o_RX_DV(_t15), .o_RX_Byte(_t16), .o_SPI_Clk(_t17), .o_SPI_MOSI(_t18));
    assign o_TX_Ready = ~i_TX_DV & (state_is_Idle ? 1'b1 : state_is_Transfer ? _t14 & _t83 : 1'b0);
    assign o_RX_Count = rx_count;
    assign o_RX_DV = _t15;
    assign o_RX_Byte = _t16;
    assign o_SPI_Clk = _t17;
    assign o_SPI_MOSI = _t18;
    assign o_SPI_CS_n = cs_n;
    /* verilator lint_on SYNCASYNCNET */
endmodule
