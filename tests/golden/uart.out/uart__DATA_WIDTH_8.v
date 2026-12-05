`timescale 1ns / 1ns
module uart__DATA_WIDTH_8 (
    input wire clk,
    input wire rst,
    input wire [7:0] s_axis_tdata,
    input wire s_axis_tvalid,
    input wire m_axis_tready,
    input wire rxd,
    input wire [15:0] prescale,
    output wire s_axis_tready,
    output wire [7:0] m_axis_tdata,
    output wire m_axis_tvalid,
    output wire txd,
    output wire tx_busy,
    output wire rx_busy,
    output wire rx_overrun_error,
    output wire rx_frame_error
);
    wire _t30;
    wire _t23 = _t30;
    wire _t24;
    wire _t5 = _t24;
    wire [7:0] _t17;
    wire [7:0] _t6 = _t17;
    wire _t16;
    wire _t7 = _t16;
    wire _t31;
    wire _t8 = _t31;
    wire _t32;
    wire _t9 = _t32;
    wire _t18;
    wire _t10 = _t18;
    wire _t19;
    wire _t11 = _t19;
    wire _t20;
    wire _t12 = _t20;
    wire _t13 = rxd;
    wire [15:0] _t14 = prescale;
    wire _t15 = m_axis_tready;
    wire [7:0] _t21 = s_axis_tdata;
    wire _t22 = s_axis_tvalid;
    wire _t25;
    wire [7:0] _t26;
    wire _t27 = _t25;
    wire [7:0] _t28 = _t26;
    wire [15:0] _t29 = prescale;
    UartRx__W_8 rx (.clk(clk), .rst(rst), .rxd(_t13), .prescale(_t14), .dst_ready(_t15), .dst_valid(_t16), .dst_data(_t17), .busy(_t18), .overrun_error(_t19), .frame_error(_t20));
    AsStream__T_u8 s_axis (.data(_t21), .valid(_t22), .dst_ready(_t23), .ready(_t24), .dst_valid(_t25), .dst_data(_t26));
    UartTx__W_8 tx (.clk(clk), .rst(rst), .src_valid(_t27), .src_data(_t28), .prescale(_t29), .src_ready(_t30), .txd(_t31), .busy(_t32));
    assign s_axis_tready = _t5;
    assign m_axis_tdata = _t6;
    assign m_axis_tvalid = _t7;
    assign txd = _t8;
    assign tx_busy = _t9;
    assign rx_busy = _t10;
    assign rx_overrun_error = _t11;
    assign rx_frame_error = _t12;
endmodule
